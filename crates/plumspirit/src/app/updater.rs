//! v1.1 V11-UPD-02 — signed, staged, reversible portable updates (contract
//! §032A/B/C; D17). See `docs/v1_1/release/UPDATES.md`.
//!
//! **Trust.** A release that can be installed automatically carries `update.json` (what to install: version, package
//! name and address, size, SHA-256) and `update.json.minisig`, its Minisign (Ed25519, pre-hashed) signature made on the
//! owner's PC. PlumSpirit installs nothing unless that signature verifies against a public key built into this program
//! ([`UPDATE_KEYS`]); legacy (non-pre-hashed) signatures are refused. The manifest must name PlumSpirit, a version
//! newer than this one (no downgrade or replay of an old signed release), and a package under
//! `https://github.com/gitouko/PlumSpirit/releases/download/`. The package must then have exactly the signed size and
//! SHA-256. GitHub's own answer is only a pointer: everything that matters is signed.
//!
//! **Staging.** The package is downloaded to `.plumspirit-update\` next to the program and unpacked there with bounded,
//! path-checked extraction (no `..`, absolute paths, drive letters, reserved device names or links; at most 10,000
//! files and 1 GiB), CRC-checked per file. The program folder is not touched until the user chooses *Restart to
//! Update*.
//!
//! **Install and rollback.** After the window closes (the project saved or unchanged), each file of the new version
//! replaces its counterpart; the replaced files are moved — never deleted — into a backup folder, and a journal records
//! every step first, so a failure part-way is undone. The new PlumSpirit is started with `--confirm-update`; it
//! confirms once its first frame is drawn. If it exits or does not confirm within [`CONFIRM_TIMEOUT`], the old files
//! are moved back and the old version is started again. A journal left by a power loss is rolled back at the next
//! start. Only files in the package are replaced: SoundFonts and anything the user added stay; settings live in
//! `%APPDATA%` and are untouched.

use crate::archive::zip::{Crc, EntryKind, ZipFile};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The public keys update manifests must be signed with (Minisign format). The first is the owner's release key; a
/// backup key can be added here so a lost or retired key can be replaced without a manual update.
pub const UPDATE_KEYS: &[&str] = &[
    // key id 6513168B725018CB (plumspirit-update.pub, 2026-11-15)
    "RWTLGFByixYTZcwLuyp3v0v2WNifILLEeBLFi2e7br9lzCXQDodRPWGl",
];

pub const MANIFEST_ASSET: &str = "update.json";
pub const SIGNATURE_ASSET: &str = "update.json.minisig";
/// Every download address must start with this.
pub const DOWNLOAD_PREFIX: &str = "https://github.com/gitouko/PlumSpirit/releases/download/";
pub const MANIFEST_SCHEMA: u64 = 1;
/// Largest manifest or signature read.
pub const MAX_MANIFEST: usize = 64 * 1024;
/// Largest package accepted.
pub const MAX_PACKAGE: u64 = 512 << 20;
/// Most files and bytes unpacked.
pub const MAX_FILES: usize = 10_000;
pub const MAX_UNPACKED: u64 = 1 << 30;
/// How long the new version has to confirm it started.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(90);
/// The folder next to the program that holds downloads, staging, the journal and the backup.
pub const WORK_DIR: &str = ".plumspirit-update";
pub const JOURNAL: &str = "journal.json";

/// A verified update manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub asset_name: String,
    pub asset_url: String,
    pub bytes: u64,
    /// Lower-case hex.
    pub sha256: String,
    /// The program inside the package, relative to its top folder.
    pub exe: String,
    pub notes: String,
}

/// Why an update is not installed (said to the user as is).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateError(pub String);

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn fail<T>(m: impl Into<String>) -> Result<T, UpdateError> {
    Err(UpdateError(m.into()))
}

/// Checks `signature` (the `.minisig` text) over `manifest` with one of `keys`, then reads and validates the manifest.
pub fn verify_manifest(manifest: &[u8], signature: &str, keys: &[&str]) -> Result<Manifest, UpdateError> {
    if manifest.len() > MAX_MANIFEST || signature.len() > MAX_MANIFEST {
        return fail("The update description is too large; nothing was installed.");
    }
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|_| UpdateError("The update's signature could not be read; nothing was installed.".into()))?;
    let mut matched = false;
    for k in keys {
        let Ok(pk) = minisign_verify::PublicKey::from_base64(k) else {
            continue;
        };
        match pk.verify(manifest, &sig, false) {
            Ok(()) => {
                matched = true;
                break;
            }
            Err(minisign_verify::Error::UnexpectedKeyId) => continue,
            Err(_) => {
                return fail(
                    "The update's signature does not match its description: it may have been altered. Nothing was installed.",
                );
            }
        }
    }
    if !matched {
        return fail("The update is not signed with PlumSpirit's release key. Nothing was installed.");
    }
    parse_manifest(manifest)
}

fn parse_manifest(bytes: &[u8]) -> Result<Manifest, UpdateError> {
    let bad = |m: &str| UpdateError(format!("The update description is invalid ({m}); nothing was installed."));
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| bad("not JSON"))?;
    if v.get("schema").and_then(|s| s.as_u64()) != Some(MANIFEST_SCHEMA) {
        return Err(bad("unknown schema"));
    }
    if v.get("product").and_then(|s| s.as_str()) != Some("PlumSpirit") {
        return Err(bad("not PlumSpirit"));
    }
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let version = s("version").ok_or_else(|| bad("no version"))?;
    if super::update_check::parse_version(&version).is_none() {
        return Err(bad("version"));
    }
    let a = v.get("package").ok_or_else(|| bad("no package"))?;
    let g = |k: &str| a.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let asset_name = g("name").ok_or_else(|| bad("package name"))?;
    let asset_url = g("url").ok_or_else(|| bad("package address"))?;
    let bytes_n = a.get("bytes").and_then(|x| x.as_u64()).ok_or_else(|| bad("package size"))?;
    let sha256 = g("sha256").ok_or_else(|| bad("package hash"))?.to_ascii_lowercase();
    let exe = g("exe").ok_or_else(|| bad("program path"))?;
    if !(asset_url.starts_with(DOWNLOAD_PREFIX)
        && asset_url.len() < 400
        && asset_url.ends_with(".zip")
        && asset_url.chars().all(|c| c.is_ascii_graphic())
        && !asset_url.contains("/../")
        && !asset_url.contains(['?', '#', '\\']))
    {
        return Err(bad("the package is not on PlumSpirit's release page"));
    }
    if !asset_url.ends_with(&format!("/{asset_name}")) {
        return Err(bad("package name and address differ"));
    }
    if bytes_n == 0 || bytes_n > MAX_PACKAGE {
        return Err(bad("package size"));
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("package hash"));
    }
    let exe_path = safe_relative(&exe).ok_or_else(|| bad("program path"))?;
    if !exe_path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("PlumSpirit.exe")) {
        return Err(bad("program path"));
    }
    let notes = s("notes").unwrap_or_default().chars().take(4_000).collect();
    Ok(Manifest { version, asset_name, asset_url, bytes: bytes_n, sha256, exe, notes })
}

/// A manifest is offered only when it is newer than this build (an older
/// or equal signed release is never installed again).
pub fn accept(m: &Manifest, current: &str) -> Result<(), UpdateError> {
    if super::update_check::is_newer(&m.version, current) {
        Ok(())
    } else {
        fail(format!(
            "The signed update is version {}, not newer than this PlumSpirit ({current}); nothing was installed.",
            m.version
        ))
    }
}

/// A path inside the package: relative, `/`-separated, no `..`, no root,
/// drive, `:` or `\`, no Windows device names, no empty or dot parts.
pub fn safe_relative(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.len() > 400 || name.contains(['\\', ':', '\0']) || name.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in name.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.ends_with(['.', ' ']) {
            return None;
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return None;
        }
        if part.chars().any(|c| c.is_control() || "<>\"|?*".contains(c)) {
            return None;
        }
        out.push(part);
    }
    debug_assert!(out.components().all(|c| matches!(c, Component::Normal(_))));
    Some(out)
}

/// Writes the package while hashing it; refuses more than the signed size and checks size and hash at the end.
pub struct PackageSink<W: Write> {
    out: W,
    hasher: sha2::Sha256,
    written: u64,
    limit: u64,
}

impl<W: Write> PackageSink<W> {
    pub fn new(out: W, m: &Manifest) -> Self {
        use sha2::Digest;
        PackageSink { out, hasher: sha2::Sha256::new(), written: 0, limit: m.bytes }
    }

    pub fn write(&mut self, buf: &[u8]) -> Result<(), UpdateError> {
        use sha2::Digest;
        self.written += buf.len() as u64;
        if self.written > self.limit {
            return fail("The download is larger than the signed package; it was discarded.");
        }
        self.hasher.update(buf);
        self.out.write_all(buf).map_err(|e| UpdateError(format!("The download could not be saved: {e}")))
    }

    /// Size and SHA-256 against the manifest.
    pub fn finish(mut self, m: &Manifest) -> Result<(), UpdateError> {
        use sha2::Digest;
        self.out.flush().map_err(|e| UpdateError(format!("The download could not be saved: {e}")))?;
        if self.written != m.bytes {
            return fail("The download is incomplete; it was discarded.");
        }
        let got: String = self.hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != m.sha256 {
            return fail("The download does not match the signed package (SHA-256); it was discarded.");
        }
        Ok(())
    }
}

/// Unpacks the checked package into `staging` (emptied first). The package's one top folder (if all files share it) is
/// dropped. Returns the files and the program, relative to the top.
pub fn extract(package: &Path, staging: &Path, m: &Manifest) -> Result<(Vec<PathBuf>, PathBuf), UpdateError> {
    let io = |e: std::io::Error| UpdateError(format!("The update could not be unpacked: {e}"));
    let file = std::fs::File::open(package).map_err(io)?;
    let mut z = ZipFile::open(file, "The update package").map_err(|e| UpdateError(e.user_message()))?;
    let entries: Vec<_> = z.entries().to_vec();
    if entries.len() > MAX_FILES {
        return fail("The update package has too many files.");
    }
    let mut files = Vec::new();
    for e in &entries {
        match e.kind {
            EntryKind::Directory => continue,
            EntryKind::Symlink => {
                return fail("The update package contains a link; nothing was installed.");
            }
            EntryKind::File => {}
        }
        let p = safe_relative(&e.name).ok_or_else(|| {
            UpdateError(format!("The update package has an unsafe path ({}); nothing was installed.", e.name))
        })?;
        files.push((e.clone(), p));
    }
    // The common top folder.
    let top = files.first().and_then(|(_, p)| {
        let first = p.components().next()?;
        (p.components().count() > 1
            && files.iter().all(|(_, q)| q.components().count() > 1 && q.components().next() == Some(first)))
        .then(|| PathBuf::from(first.as_os_str()))
    });
    let total: u64 = files.iter().map(|(e, _)| e.size).sum();
    if total > MAX_UNPACKED {
        return fail("The update package is too large when unpacked.");
    }
    if staging.exists() {
        std::fs::remove_dir_all(staging).map_err(io)?;
    }
    std::fs::create_dir_all(staging).map_err(io)?;
    let mut out = Vec::new();
    for (e, p) in files {
        z.check(&e).map_err(|_| {
            UpdateError(format!("The update package stores {} in a way PlumSpirit cannot read.", e.name))
        })?;
        let rel = match &top {
            Some(t) => p.strip_prefix(t).map(Path::to_path_buf).unwrap_or(p),
            None => p,
        };
        let dst = staging.join(&rel);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        let (r, _) = z.reader(&e, "The update package").map_err(|e| UpdateError(e.user_message()))?;
        let mut r = Crc::new(r, e.crc32, e.size).take(e.size + 1);
        let mut f = std::fs::File::create(&dst).map_err(io)?;
        let n = std::io::copy(&mut r, &mut f).map_err(io)?;
        if n != e.size {
            return fail("The update package is damaged; nothing was installed.");
        }
        out.push(rel);
    }
    let exe = safe_relative(&m.exe).unwrap_or_default();
    let exe = match &top {
        Some(t) => exe.strip_prefix(t).map(Path::to_path_buf).unwrap_or(exe),
        None => exe,
    };
    if !out.contains(&exe) {
        return fail("The update package has no PlumSpirit.exe; nothing was installed.");
    }
    Ok((out, exe))
}

// ----------------------------------------------------------- install

/// One file of an install: replaced (`existed`) or added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub rel: PathBuf,
    pub existed: bool,
}

/// The install journal, written before every change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Journal {
    pub from: String,
    pub to: String,
    pub done: Vec<Step>,
    pub confirmed: bool,
}

impl Journal {
    fn to_json(&self) -> String {
        serde_json::json!({
            "from": self.from,
            "to": self.to,
            "confirmed": self.confirmed,
            "done": self.done.iter().map(|s| serde_json::json!({
                "rel": s.rel.to_string_lossy().replace('\\', "/"),
                "existed": s.existed,
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }

    fn from_json(t: &str) -> Option<Journal> {
        let v: serde_json::Value = serde_json::from_str(t).ok()?;
        let mut done = Vec::new();
        for s in v.get("done")?.as_array()? {
            done.push(Step { rel: safe_relative(s.get("rel")?.as_str()?)?, existed: s.get("existed")?.as_bool()? });
        }
        Some(Journal {
            from: v.get("from")?.as_str()?.to_string(),
            to: v.get("to")?.as_str()?.to_string(),
            done,
            confirmed: v.get("confirmed")?.as_bool()?,
        })
    }
}

/// The work folders of an install folder.
#[derive(Clone, Debug)]
pub struct Dirs {
    pub install: PathBuf,
}

impl Dirs {
    pub fn work(&self) -> PathBuf {
        self.install.join(WORK_DIR)
    }
    pub fn staging(&self) -> PathBuf {
        self.work().join("staging")
    }
    pub fn backup(&self) -> PathBuf {
        self.work().join("backup")
    }
    pub fn package(&self) -> PathBuf {
        self.work().join("package.zip")
    }
    pub fn journal(&self) -> PathBuf {
        self.work().join(JOURNAL)
    }
    pub fn confirm_marker(&self) -> PathBuf {
        self.work().join("started.ok")
    }

    fn write_journal(&self, j: &Journal) -> std::io::Result<()> {
        let tmp = self.work().join("journal.tmp");
        std::fs::write(&tmp, j.to_json())?;
        std::fs::rename(&tmp, self.journal())
    }

    pub fn read_journal(&self) -> Option<Journal> {
        Journal::from_json(&std::fs::read_to_string(self.journal()).ok()?)
    }
}

fn mv(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::rename(from, to)
}

/// Installs the staged `files` over the install folder (see the module
/// notes). On any error everything done so far is undone.
pub fn apply(dirs: &Dirs, files: &[PathBuf], from: &str, to: &str) -> Result<Journal, UpdateError> {
    let io = |e: std::io::Error| UpdateError(format!("The update could not be installed: {e}"));
    let backup = dirs.backup();
    if backup.exists() {
        std::fs::remove_dir_all(&backup).map_err(io)?;
    }
    let _ = std::fs::remove_file(dirs.confirm_marker());
    let mut j = Journal { from: from.into(), to: to.into(), done: Vec::new(), confirmed: false };
    dirs.write_journal(&j).map_err(io)?;
    for rel in files {
        let target = dirs.install.join(rel);
        let staged = dirs.staging().join(rel);
        let existed = target.exists();
        // Record first: a crash between the record and the move rolls back
        // a step that did not happen, which is harmless (checked there).
        j.done.push(Step { rel: rel.clone(), existed });
        let r = dirs
            .write_journal(&j)
            .and_then(|_| if existed { mv(&target, &backup.join(rel)) } else { Ok(()) })
            .and_then(|_| mv(&staged, &target));
        if let Err(e) = r {
            let _ = rollback(dirs, &j);
            return Err(io(e));
        }
    }
    Ok(j)
}

/// Undoes `j`: added files go, replaced files come back from the backup.
pub fn rollback(dirs: &Dirs, j: &Journal) -> Result<(), UpdateError> {
    let mut problems = Vec::new();
    for s in j.done.iter().rev() {
        let target = dirs.install.join(&s.rel);
        let saved = dirs.backup().join(&s.rel);
        if s.existed {
            if saved.exists() {
                // A running program cannot be deleted on Windows but can be
                // moved aside: move the new file away first.
                if target.exists() {
                    let aside = dirs.work().join("rolled-back").join(&s.rel);
                    let _ = std::fs::remove_file(&aside);
                    if mv(&target, &aside).is_err() {
                        let _ = std::fs::remove_file(&target);
                    }
                }
                if let Err(e) = mv(&saved, &target) {
                    problems.push(format!("{}: {e}", s.rel.display()));
                }
            }
        } else if target.exists() {
            let aside = dirs.work().join("rolled-back").join(&s.rel);
            let _ = std::fs::remove_file(&aside);
            if mv(&target, &aside).is_err() && std::fs::remove_file(&target).is_err() {
                problems.push(format!("{} could not be removed", s.rel.display()));
            }
        }
    }
    let _ = std::fs::remove_file(dirs.journal());
    if problems.is_empty() {
        Ok(())
    } else {
        fail(format!("The previous version could not be fully restored: {}", problems.join("; ")))
    }
}

/// After a confirmed start: the journal is marked confirmed, then the backup, staging and package are removed (what
/// cannot be removed yet — the old program while it exits — is retried at the next start).
pub fn finish(dirs: &Dirs) {
    if let Some(mut j) = dirs.read_journal() {
        j.confirmed = true;
        let _ = dirs.write_journal(&j);
    }
    let gone = [dirs.backup(), dirs.staging(), dirs.work().join("rolled-back")]
        .iter()
        .all(|d| !d.exists() || std::fs::remove_dir_all(d).is_ok());
    let _ = std::fs::remove_file(dirs.package());
    // The marker goes last: the old program may still be watching for it
    // until its own file (in the backup) could be removed.
    if gone {
        let _ = std::fs::remove_file(dirs.confirm_marker());
        let _ = std::fs::remove_file(dirs.journal());
    }
}

/// At every start: a journal that was never confirmed means an install was interrupted (power loss, a crash): it is
/// rolled back. A confirmed one is finished. Returns a message for the user when something was restored.
pub fn recover(dirs: &Dirs, confirming: bool) -> Option<String> {
    let j = dirs.read_journal()?;
    if j.confirmed {
        finish(dirs);
        return None;
    }
    if confirming {
        return None;
    }
    match rollback(dirs, &j) {
        Ok(()) => Some(format!(
            "An update to {} did not finish; PlumSpirit {} was restored. Restart PlumSpirit to use it.",
            j.to, j.from
        )),
        Err(e) => Some(e.0),
    }
}

/// How a trial start went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    Confirmed,
    Exited,
    TimedOut,
}

/// Waits for the new version: `confirmed` true → done; `alive` false (it exited) or the timeout → failed.
pub fn watch(
    mut confirmed: impl FnMut() -> bool, mut alive: impl FnMut() -> bool, timeout: Duration, step: Duration,
) -> Trial {
    let start = std::time::Instant::now();
    loop {
        if confirmed() {
            return Trial::Confirmed;
        }
        if !alive() {
            // A last look: it may have confirmed just before exiting.
            return if confirmed() { Trial::Confirmed } else { Trial::Exited };
        }
        if start.elapsed() >= timeout {
            return Trial::TimedOut;
        }
        std::thread::sleep(step);
    }
}

/// What the old program does after its window closed: install, start the new version, watch it, and roll back (starting
/// the old version again) when it does not confirm. `spawn` starts a program with arguments and returns a liveness
/// probe and a kill switch.
pub fn install_and_restart<S, P, K>(
    dirs: &Dirs, files: &[PathBuf], exe: &Path, from: &str, to: &str, mut spawn: S, timeout: Duration,
) -> Result<Trial, UpdateError>
where
    S: FnMut(&Path, &[String]) -> std::io::Result<(P, K)>,
    P: FnMut() -> bool,
    K: FnOnce(),
{
    let j = apply(dirs, files, from, to)?;
    let marker = dirs.confirm_marker();
    let args = vec!["--confirm-update".to_string(), marker.to_string_lossy().into_owned()];
    let trial = match spawn(&dirs.install.join(exe), &args) {
        Ok((alive, kill)) => {
            let t = watch(|| marker.exists(), alive, timeout, Duration::from_millis(250));
            if t == Trial::TimedOut {
                kill();
            }
            t
        }
        Err(_) => Trial::Exited,
    };
    if trial == Trial::Confirmed {
        return Ok(trial);
    }
    rollback(dirs, &j)?;
    let _ = spawn(&dirs.install.join(exe), &["--update-rolled-back".to_string(), to.to_string()]);
    Ok(trial)
}

// ----------------------------------------------------------- the app

impl Dirs {
    /// The running program's folder.
    pub fn of_running_program() -> Option<Dirs> {
        let exe = std::env::current_exe().ok()?;
        Some(Dirs { install: exe.parent()?.to_path_buf() })
    }
}

/// An install asked for by *Restart to Update*, run by `main` once the window has closed.
#[derive(Clone, Debug)]
pub struct Pending {
    pub dirs: Dirs,
    pub staged: Staged,
    pub from: String,
    pub asked: std::time::Instant,
}

static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

pub fn set_pending(p: Option<Pending>) {
    if let Ok(mut g) = PENDING.lock() {
        *g = p;
    }
}

pub fn pending() -> Option<Pending> {
    PENDING.lock().ok().and_then(|g| g.clone())
}

/// `main`, after the window closed: installs a pending update and starts
/// the new version (or, when it does not confirm, the old one again).
pub fn run_pending() {
    let Some(p) = pending() else {
        return;
    };
    set_pending(None);
    let spawn = |exe: &Path, args: &[String]| -> std::io::Result<(Box<dyn FnMut() -> bool>, Box<dyn FnOnce()>)> {
        let child = std::rc::Rc::new(std::cell::RefCell::new(
            std::process::Command::new(exe).args(args).current_dir(exe.parent().unwrap_or(Path::new("."))).spawn()?,
        ));
        let c2 = child.clone();
        Ok((
            Box::new(move || matches!(child.borrow_mut().try_wait(), Ok(None))),
            Box::new(move || {
                let _ = c2.borrow_mut().kill();
            }),
        ))
    };
    let r = install_and_restart(
        &p.dirs,
        &p.staged.files,
        &p.staged.exe,
        &p.from,
        &p.staged.manifest.version,
        |e: &Path, a: &[String]| spawn(e, a).map(|(alive, kill)| (alive, kill)),
        CONFIRM_TIMEOUT,
    );
    match r {
        Ok(t) => log::info!("update to {}: {t:?}", p.staged.manifest.version),
        Err(e) => {
            log::error!("update to {} failed: {e}", p.staged.manifest.version);
            crate::platform::show_fatal_error("PlumSpirit update", &e.0);
        }
    }
}

/// The new version, after its first frame: confirm the start (the old program, watching, then exits) and clean up the
/// backup once the old program is gone.
pub fn confirm_started(marker: PathBuf) {
    let Some(work) = marker.parent().map(Path::to_path_buf) else {
        return;
    };
    let Some(install) = work.parent().map(Path::to_path_buf) else {
        return;
    };
    if work.file_name().and_then(|n| n.to_str()) != Some(WORK_DIR) {
        return;
    }
    let dirs = Dirs { install };
    if let Some(mut j) = dirs.read_journal() {
        j.confirmed = true;
        let _ = dirs.write_journal(&j);
    }
    let _ = std::fs::write(&marker, b"ok");
    std::thread::Builder::new()
        .name("plumspirit-update-cleanup".into())
        .spawn(move || {
            for _ in 0..30 {
                std::thread::sleep(Duration::from_secs(2));
                finish(&dirs);
                if dirs.read_journal().is_none() {
                    break;
                }
            }
        })
        .ok();
}

// ----------------------------------------------------------- network

/// GET `url` over HTTPS (redirects followed by WinHTTP, HTTPS only), each chunk to `sink`; at most `limit` bytes.
#[cfg(windows)]
pub fn https_get(
    url: &str, limit: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
) -> Result<(), UpdateError> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    struct H(*mut core::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle WinHTTP returned, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return fail("Only HTTPS addresses are used.");
    };
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let offline = || UpdateError("PlumSpirit could not reach GitHub (offline?).".into());
    let agent = wide(&format!("PlumSpirit/{} (update)", super::update_check::current_version()));
    // SAFETY: every pointer is a live NUL-terminated UTF-16 string or null where WinHTTP allows it; handles are closed
    // by `H`; the read buffer outlives each call.
    unsafe {
        let s = H(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0));
        if s.0.is_null() {
            return Err(offline());
        }
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 30_000, 30_000);
        let h = wide(host);
        let c = H(WinHttpConnect(s.0, h.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if c.0.is_null() {
            return Err(offline());
        }
        let (verb, p) = (wide("GET"), wide(&path));
        let r = H(WinHttpOpenRequest(c.0, verb.as_ptr(), p.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() {
            return Err(offline());
        }
        // Never follow a redirect from HTTPS to HTTP.
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        WinHttpSetOption(r.0, WINHTTP_OPTION_REDIRECT_POLICY, (&policy as *const u32).cast(), 4);
        if WinHttpSendRequest(r.0, null(), 0, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(r.0, null_mut()) == 0 {
            return Err(offline());
        }
        let mut status: u32 = 0;
        let mut len: u32 = 4;
        if WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut len,
            null_mut(),
        ) == 0
            || status != 200
        {
            return fail(format!("GitHub answered with status {status}; try again later."));
        }
        let mut buf = vec![0u8; 1 << 16];
        let mut total = 0u64;
        loop {
            let mut read: u32 = 0;
            if WinHttpReadData(r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read) == 0 {
                return Err(offline());
            }
            if read == 0 {
                return Ok(());
            }
            total += u64::from(read);
            if total > limit {
                return fail("The download is larger than expected; it was stopped.");
            }
            sink(&buf[..read as usize])?;
        }
    }
}

#[cfg(not(windows))]
pub fn https_get(
    _url: &str, _limit: u64, _sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
) -> Result<(), UpdateError> {
    fail("Automatic updates are available on Windows.")
}

/// Everything a staged update needs to be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub manifest: Manifest,
    pub files: Vec<PathBuf>,
    /// The program, relative to the install folder.
    pub exe: PathBuf,
}

/// Downloads, verifies and unpacks an update (on a background thread): manifest + signature → verified, newer → package
/// hashed → unpacked. `get` fetches a URL into a sink (WinHTTP on Windows; tests pass a fake).
pub fn stage(
    dirs: &Dirs, manifest_url: &str, signature_url: &str, current: &str, keys: &[&str],
    get: &dyn Fn(&str, u64, &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>) -> Result<(), UpdateError>,
    progress: &dyn Fn(u64, u64),
) -> Result<Staged, UpdateError> {
    for u in [manifest_url, signature_url] {
        if !u.starts_with(DOWNLOAD_PREFIX) {
            return fail("The update is not on PlumSpirit's release page; nothing was installed.");
        }
    }
    let small = |url: &str| -> Result<Vec<u8>, UpdateError> {
        let mut v = Vec::new();
        get(url, MAX_MANIFEST as u64, &mut |b| {
            v.extend_from_slice(b);
            Ok(())
        })?;
        Ok(v)
    };
    let manifest = small(manifest_url)?;
    let sig = String::from_utf8(small(signature_url)?)
        .map_err(|_| UpdateError("The update's signature could not be read; nothing was installed.".into()))?;
    let m = verify_manifest(&manifest, &sig, keys)?;
    accept(&m, current)?;
    let io = |e: std::io::Error| UpdateError(format!("The update could not be saved: {e}"));
    std::fs::create_dir_all(dirs.work()).map_err(io)?;
    let part = dirs.work().join("package.part");
    {
        let f = std::fs::File::create(&part).map_err(io)?;
        let mut sink = PackageSink::new(std::io::BufWriter::new(f), &m);
        let mut done = 0u64;
        let r = get(&m.asset_url, m.bytes, &mut |b| {
            sink.write(b)?;
            done += b.len() as u64;
            progress(done, m.bytes);
            Ok(())
        });
        if let Err(e) = r.and_then(|_| sink.finish(&m)) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    }
    std::fs::rename(&part, dirs.package()).map_err(io)?;
    let (files, exe) = extract(&dirs.package(), &dirs.staging(), &m)?;
    Ok(Staged { manifest: m, files, exe })
}

#[cfg(test)]
#[path = "updater_tests.rs"]
mod tests;
