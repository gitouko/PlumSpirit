//! Check for Updates (v1.1 V11-UPD-01, DOCX p.11; D17). Notify-only: at start (Settings → *Check for Updates at Start*,
//! on by default) and from Help → *Check for Updates…*, a background thread asks GitHub for the latest release of
//! `gitouko/PlumSpirit`. When it is newer than this build, a window says so with *Open Download Page*, *Ignore This
//! Version* and *Later*.
//!
//! v1.1 V11-UPD-02: a release that publishes a signed `update.json` (see
//! `updater.rs`) also offers *Download and Install*: the manifest is checked
//! against the release key built into PlumSpirit before anything is
//! downloaded, the package against the signed SHA-256, and the install is
//! staged, journaled and rolled back if the new version does not start.
//! Releases without a signed manifest keep the manual download. The check
//! never blocks the window, needs no network to
//! start (offline: the automatic check says nothing; the manual one says it
//! could not reach GitHub), and opens only `https://github.com/gitouko/
//! PlumSpirit/…` pages.

use super::PlumSpiritApp;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// The release the check asks for.
pub const REPO: &str = "gitouko/PlumSpirit";
#[cfg(windows)]
const API_HOST: &str = "api.github.com";
#[cfg(windows)]
const API_PATH: &str = "/repos/gitouko/PlumSpirit/releases/latest";
/// The release page (also where *Open Download Page* goes when a release has no page of its own).
pub const RELEASES_PAGE: &str = "https://github.com/gitouko/PlumSpirit/releases/latest";
/// Most bytes of the answer read (a release answer is a few kilobytes).
#[cfg(windows)]
const MAX_ANSWER: usize = 1 << 20;

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The tag ("v1.2.0").
    pub tag: String,
    pub name: String,
    /// Its page on github.com (checked to be under the repository).
    pub page: String,
    /// V11-UPD-02: the release's `update.json` and `update.json.minisig` downloads (both under the repository's release
    /// downloads), when published.
    pub signed: Option<(String, String)>,
}

/// A version as (major, minor, patch, pre-release?) — "1.1.0", "v1.2", "1.1.0-beta2".
pub fn parse_version(text: &str) -> Option<(u64, u64, u64, bool)> {
    let t = text.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match t.split_once(['-', '+']) {
        Some((c, rest)) => (c, !rest.is_empty() && t.contains('-')),
        None => (t, false),
    };
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().map_or(Some(0), |s| s.parse().ok())?;
    let patch = it.next().map_or(Some(0), |s| s.parse().ok())?;
    if it.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

/// Whether `latest` is newer than `current` (a final release is newer than a pre-release of the same number).
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => (l.0, l.1, l.2, !l.3) > (c.0, c.1, c.2, !c.3),
        _ => false,
    }
}

/// Reads GitHub's "latest release" answer. Drafts and pre-releases are not
/// offered; a page outside the repository is replaced by [`RELEASES_PAGE`].
pub fn parse_latest(json: &str) -> Result<Release, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "GitHub's answer could not be read.".to_string())?;
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true)
        || v.get("prerelease").and_then(|d| d.as_bool()) == Some(true)
    {
        return Err("The latest release is a draft or a pre-release.".into());
    }
    let tag = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .filter(|t| parse_version(t).is_some())
        .ok_or("GitHub's answer has no release version.")?
        .to_string();
    let name = v.get("name").and_then(|t| t.as_str()).unwrap_or(&tag).chars().take(120).collect();
    let page =
        v.get("html_url").and_then(|t| t.as_str()).filter(|u| is_repo_page(u)).unwrap_or(RELEASES_PAGE).to_string();
    let asset = |want: &str| {
        v.get("assets")?.as_array()?.iter().find_map(|a| {
            (a.get("name")?.as_str()? == want)
                .then(|| a.get("browser_download_url")?.as_str().map(String::from))
                .flatten()
                .filter(|u| u.starts_with(super::updater::DOWNLOAD_PREFIX) && u.len() < 400)
        })
    };
    let signed = asset(super::updater::MANIFEST_ASSET).zip(asset(super::updater::SIGNATURE_ASSET));
    Ok(Release { tag, name, page, signed })
}

/// Only pages of the repository are ever opened.
pub fn is_repo_page(url: &str) -> bool {
    let prefix = format!("https://github.com/{REPO}/");
    url.starts_with(&prefix) && url.len() < 300 && url.chars().all(|c| c.is_ascii_graphic())
}

/// Where a check stands.
#[derive(Debug, Default)]
pub struct UpdateCheck {
    rx: Option<Receiver<Result<Release, String>>>,
    /// Asked from the Help menu: say the result even when there is nothing new or GitHub cannot be reached.
    manual: bool,
    /// What the window shows (`None`: no window).
    pub window: Option<Shown>,
    /// The automatic check ran (once per start).
    pub started: bool,
    /// V11-UPD-02: a staging thread's progress and result.
    stage_rx: Option<Receiver<StageMsg>>,
    /// A verified, staged update waiting for *Restart to Update*.
    pub staged: Option<super::updater::Staged>,
}

/// What the staging thread reports.
#[derive(Debug)]
pub enum StageMsg {
    Progress(u64, u64),
    Done(Result<super::updater::Staged, super::updater::UpdateError>),
}

/// What the window says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Newer(Release),
    /// V11-UPD-02: downloading and checking (bytes so far, of).
    Installing(String, u64, u64),
    /// Staged and verified: *Restart to Update*.
    Ready(String),
    InstallFailed(String),
    UpToDate(String),
    Failed(String),
    Checking,
}

/// The current build's version.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

impl UpdateCheck {
    /// Starts a check on a background thread (`fetch` gets the answer).
    pub fn start(&mut self, manual: bool, fetch: fn() -> Result<String, String>) {
        if self.rx.is_some() {
            self.manual |= manual;
            return;
        }
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("plumspirit-update-check".into())
            .spawn(move || {
                let _ = tx.send(fetch().and_then(|j| parse_latest(&j)));
            })
            .ok();
        self.rx = Some(rx);
        self.manual = manual;
        if manual {
            self.window = Some(Shown::Checking);
        }
    }

    /// Takes a finished check's result (cheap; every frame).
    pub fn poll(&mut self, ignored: Option<&str>) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The update check stopped.".into()),
        };
        self.rx = None;
        self.finish(r, ignored);
        true
    }

    /// A check's result: what (if anything) the window shows.
    pub fn finish(&mut self, r: Result<Release, String>, ignored: Option<&str>) {
        let manual = std::mem::take(&mut self.manual);
        self.window = match r {
            Ok(rel) if is_newer(&rel.tag, current_version()) => {
                if !manual && ignored == Some(rel.tag.as_str()) {
                    None
                } else {
                    Some(Shown::Newer(rel))
                }
            }
            Ok(rel) => manual.then(|| Shown::UpToDate(rel.tag)),
            Err(e) => manual.then(|| Shown::Failed(e)),
        };
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }
}

/// The answer from GitHub (Windows: WinHTTP over HTTPS with the system's
/// proxy and certificates; a few seconds at most).
#[cfg(windows)]
pub fn fetch_latest() -> Result<String, String> {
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
    let offline = || "PlumSpirit could not reach GitHub (offline?).".to_string();
    let agent = wide(&format!("PlumSpirit/{} (update check)", current_version()));
    // SAFETY: every pointer is a live NUL-terminated UTF-16 string or null
    // where WinHTTP allows it; handles are closed by `H`.
    unsafe {
        let s = H(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0));
        if s.0.is_null() {
            return Err(offline());
        }
        WinHttpSetTimeouts(s.0, 5_000, 5_000, 8_000, 8_000);
        let host = wide(API_HOST);
        let c = H(WinHttpConnect(s.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if c.0.is_null() {
            return Err(offline());
        }
        let (verb, path) = (wide("GET"), wide(API_PATH));
        let r = H(WinHttpOpenRequest(c.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() {
            return Err(offline());
        }
        let headers = wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
        if WinHttpSendRequest(r.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(r.0, null_mut()) == 0
        {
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
        {
            return Err(offline());
        }
        if status == 404 {
            return Err("No release of PlumSpirit is published on GitHub yet.".into());
        }
        if status != 200 {
            return Err(format!("GitHub answered with status {status}; try again later."));
        }
        let mut body: Vec<u8> = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(r.0, &mut avail) == 0 {
                return Err(offline());
            }
            if avail == 0 {
                break;
            }
            let start = body.len();
            let want = (avail as usize).min(MAX_ANSWER.saturating_sub(start));
            if want == 0 {
                return Err("GitHub's answer is too long.".into());
            }
            body.resize(start + want, 0);
            let mut read: u32 = 0;
            if WinHttpReadData(r.0, body[start..].as_mut_ptr().cast(), want as u32, &mut read) == 0 {
                return Err(offline());
            }
            body.truncate(start + read as usize);
        }
        String::from_utf8(body).map_err(|_| "GitHub's answer could not be read.".to_string())
    }
}

/// Elsewhere there is no system HTTPS client the program may use: the
/// check says so (the release page is still in the window).
#[cfg(not(windows))]
pub fn fetch_latest() -> Result<String, String> {
    Err("Checking for updates needs Windows; see the release page.".into())
}

/// Opens a repository page in the default browser (nothing else is opened).
pub fn open_page(url: &str) -> Result<(), String> {
    if !is_repo_page(url) {
        return Err("That address is not PlumSpirit's release page.".into());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(url)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("The browser could not be opened: {e}"))
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Open the release page in your browser.".into())
    }
}

impl PlumSpiritApp {
    /// At start, once (when the setting is on; never in tests).
    pub(super) fn start_update_check(&mut self) {
        if self.update_check.started || !self.settings.check_updates || cfg!(test) {
            return;
        }
        self.update_check.started = true;
        self.update_check.start(false, fetch_latest);
    }

    /// Help → Check for Updates….
    pub(super) fn check_updates_now(&mut self) {
        self.update_check.start(true, fetch_latest);
    }

    /// Every frame: a finished check; the window.
    pub(super) fn update_check_ui(&mut self, ctx: &egui::Context) {
        let ignored = self.settings.ignored_update.clone();
        if self.update_check.poll(ignored.as_deref()) {
            ctx.request_repaint();
        }
        if self.update_check.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        self.poll_staging(ctx);
        // Restart to Update asked the window to close; if something kept it open (a dialog, a running job), nothing is
        // installed later by surprise.
        if let Some(p) = super::updater::pending()
            && p.asked.elapsed() > std::time::Duration::from_secs(10)
        {
            super::updater::set_pending(None);
            self.set_status(
                "The update was not installed because PlumSpirit did not close. Choose Restart to Update again.",
                super::StatusKind::Warning,
            );
            self.update_check.window = Some(Shown::Ready(p.staged.manifest.version));
        }
        let Some(shown) = self.update_check.window.clone() else {
            return;
        };
        let dirty = self.open.as_ref().is_some_and(|o| o.dirty());
        let mut install: Option<(String, String, String)> = None;
        let mut restart = false;
        let mut open = true;
        let mut close = false;
        let mut ignore: Option<String> = None;
        let mut page: Option<String> = None;
        egui::Window::new("Check for Updates")
            .id(egui::Id::new("plumspirit-update-check"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                match &shown {
                    Shown::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Asking GitHub for the latest release…");
                        });
                    }
                    Shown::Newer(rel) => {
                        ui.heading(format!("PlumSpirit {} is available", rel.tag.trim_start_matches('v')));
                        ui.label(format!(
                            "You have {}. Download the new version from its release page and replace this one (your settings and plugins are kept).",
                            current_version()
                        ));
                        if rel.signed.is_some() {
                            ui.weak("Download and Install checks the release's signature against PlumSpirit's release key, then the package's SHA-256, before anything is installed. PlumSpirit restarts once to finish; if the new version does not start, this one comes back.");
                        } else {
                            ui.weak("This release has no signed update, so it is installed by hand from its page.");
                        }
                        ui.horizontal(|ui| {
                            if let Some((m, s)) = &rel.signed
                                && ui.button("Download and Install").clicked()
                            {
                                install = Some((rel.tag.clone(), m.clone(), s.clone()));
                            }
                            if ui.button("Open Download Page").clicked() {
                                page = Some(rel.page.clone());
                                close = true;
                            }
                            if ui.button("Ignore This Version").on_hover_text("The start-up check stays quiet about this version; Help → Check for Updates still shows it.").clicked() {
                                ignore = Some(rel.tag.clone());
                                close = true;
                            }
                            if ui.button("Later").clicked() {
                                close = true;
                            }
                        });
                    }
                    Shown::Installing(v, done, total) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("Downloading PlumSpirit {}…", v.trim_start_matches('v')));
                        });
                        if *total > 0 {
                            ui.add(egui::ProgressBar::new(*done as f32 / *total as f32).show_percentage().corner_radius(0.0));
                        }
                        ui.weak("Nothing is changed until you choose Restart to Update.");
                    }
                    Shown::Ready(v) => {
                        ui.heading(format!("PlumSpirit {v} is ready"));
                        ui.label("The download is verified (signature and SHA-256). PlumSpirit will close, install it, and start the new version; if it does not start, this version is restored.");
                        if dirty {
                            ui.colored_label(egui::Color32::from_rgb(230, 150, 60), "Save your project first (File → Save); PlumSpirit closes to install.");
                        }
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!dirty, egui::Button::new("Restart to Update")).clicked() {
                                restart = true;
                            }
                            if ui.button("Later").on_hover_text("The verified download stays ready until PlumSpirit closes.").clicked() {
                                close = true;
                            }
                        });
                    }
                    Shown::InstallFailed(why) => {
                        ui.label(why.as_str());
                        ui.weak("Nothing was installed; this version is unchanged.");
                        ui.horizontal(|ui| {
                            if ui.button("Open Release Page").clicked() {
                                page = Some(RELEASES_PAGE.into());
                                close = true;
                            }
                            if ui.button("OK").clicked() {
                                close = true;
                            }
                        });
                    }
                    Shown::UpToDate(tag) => {
                        ui.label(format!(
                            "PlumSpirit {} is up to date (the latest release is {}).",
                            current_version(),
                            tag
                        ));
                        if ui.button("OK").clicked() {
                            close = true;
                        }
                    }
                    Shown::Failed(why) => {
                        ui.label(why.as_str());
                        ui.horizontal(|ui| {
                            if ui.button("Open Release Page").clicked() {
                                page = Some(RELEASES_PAGE.into());
                                close = true;
                            }
                            if ui.button("OK").clicked() {
                                close = true;
                            }
                        });
                    }
                }
            });
        if let Some(tag) = ignore {
            self.settings.ignored_update = Some(tag);
            self.save_settings();
        }
        if let Some(url) = page
            && let Err(e) = open_page(&url)
        {
            self.set_status(format!("{e} ({url})"), super::StatusKind::Warning);
        }
        if let Some((tag, m, s)) = install {
            self.start_staging(tag, m, s);
        }
        if restart {
            self.restart_to_update(ctx);
        }
        if close || !open {
            // A running download goes on; its result reopens the window.
            if !matches!(self.update_check.window, Some(Shown::Installing(..))) {
                self.update_check.window = None;
            }
        }
    }

    /// V11-UPD-02: download, verify and unpack on a background thread.
    fn start_staging(&mut self, tag: String, manifest: String, signature: String) {
        let Some(dirs) = super::updater::Dirs::of_running_program() else {
            self.update_check.window = Some(Shown::InstallFailed("The program's folder could not be found.".into()));
            return;
        };
        let (tx, rx) = channel();
        self.update_check.stage_rx = Some(rx);
        self.update_check.window = Some(Shown::Installing(tag, 0, 0));
        std::thread::Builder::new()
            .name("plumspirit-update".into())
            .spawn(move || {
                let progress = |d: u64, t: u64| {
                    let _ = tx.send(StageMsg::Progress(d, t));
                };
                let r = super::updater::stage(
                    &dirs,
                    &manifest,
                    &signature,
                    current_version(),
                    super::updater::UPDATE_KEYS,
                    &super::updater::https_get,
                    &progress,
                );
                let _ = tx.send(StageMsg::Done(r));
            })
            .ok();
    }

    fn poll_staging(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.update_check.stage_rx else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        loop {
            match rx.try_recv() {
                Ok(StageMsg::Progress(d, t)) => {
                    if let Some(Shown::Installing(_, done, total)) = self.update_check.window.as_mut() {
                        *done = d;
                        *total = t;
                    }
                }
                Ok(StageMsg::Done(r)) => {
                    self.update_check.stage_rx = None;
                    self.update_check.window = Some(match r {
                        Ok(s) => {
                            let v = s.manifest.version.clone();
                            self.update_check.staged = Some(s);
                            Shown::Ready(v)
                        }
                        Err(e) => Shown::InstallFailed(e.0),
                    });
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.update_check.stage_rx = None;
                    self.update_check.window =
                        Some(Shown::InstallFailed("The download stopped unexpectedly; nothing was installed.".into()));
                    return;
                }
            }
        }
    }

    /// *Restart to Update*: the install runs after the window closes (in `main`), with the trial start and rollback.
    fn restart_to_update(&mut self, ctx: &egui::Context) {
        let Some(s) = self.update_check.staged.clone() else {
            return;
        };
        let Some(dirs) = super::updater::Dirs::of_running_program() else {
            return;
        };
        super::updater::set_pending(Some(super::updater::Pending {
            dirs,
            staged: s,
            from: current_version().to_string(),
            asked: std::time::Instant::now(),
        }));
        self.update_check.window = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, pre: bool, url: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","name":"PlumSpirit {tag}","html_url":"{url}","draft":false,"prerelease":{pre},"assets":[]}}"#
        )
    }

    #[test]
    fn versions_compare_by_number_and_a_final_beats_its_pre_release() {
        assert_eq!(parse_version("v1.1.0"), Some((1, 1, 0, false)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0, false)));
        assert_eq!(parse_version("v1.1.0-beta2"), Some((1, 1, 0, true)));
        assert_eq!(parse_version("one"), None);
        assert!(is_newer("v1.1.1", "1.1.0"));
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("1.1.0", "1.1.0-rc1"));
        assert!(!is_newer("1.1.0-rc1", "1.1.0"));
        assert!(!is_newer("v1.0.3", "1.1.0"));
        assert!(!is_newer("v1.1.0", "1.1.0"));
        assert!(!is_newer("garbage", "1.1.0"));
    }

    #[test]
    fn the_answer_is_read_safely() {
        let ok = parse_latest(&answer("v9.0.0", false, "https://github.com/gitouko/PlumSpirit/releases/tag/v9.0.0"))
            .unwrap();
        assert_eq!(ok.tag, "v9.0.0");
        assert_eq!(ok.page, "https://github.com/gitouko/PlumSpirit/releases/tag/v9.0.0");
        // A page elsewhere is never opened: the repository's page instead.
        let elsewhere = parse_latest(&answer("v9.0.0", false, "https://evil.example/x")).unwrap();
        assert_eq!(elsewhere.page, RELEASES_PAGE);
        assert!(parse_latest(&answer("v9.0.0", true, RELEASES_PAGE)).is_err(), "pre-release");
        assert!(parse_latest("{}").is_err());
        assert!(parse_latest("<html>").is_err());
        assert!(!is_repo_page("https://github.com/gitouko/PlumSpiritX/"));
        assert!(!is_repo_page("https://github.com/gitouko/PlumSpirit/releases/\"; rm"));
        assert!(open_page("https://example.com/").is_err());
    }

    #[test]
    fn automatic_checks_stay_quiet_offline_and_for_an_ignored_version() {
        let newer = Release { tag: "v99.0.0".into(), name: "x".into(), page: RELEASES_PAGE.into(), signed: None };
        let mut c = UpdateCheck::default();
        c.finish(Err("offline".into()), None);
        assert_eq!(c.window, None, "offline at start: silent");
        c.finish(Ok(Release { tag: "v0.1.0".into(), ..newer.clone() }), None);
        assert_eq!(c.window, None, "not newer: silent");
        c.finish(Ok(newer.clone()), Some("v99.0.0"));
        assert_eq!(c.window, None, "ignored: silent");
        c.finish(Ok(newer.clone()), Some("v98.0.0"));
        assert_eq!(c.window, Some(Shown::Newer(newer.clone())));
        // Manual: always says something, the ignored version too.
        c.manual = true;
        c.finish(Err("offline".into()), None);
        assert_eq!(c.window, Some(Shown::Failed("offline".into())));
        c.manual = true;
        c.finish(Ok(newer.clone()), Some("v99.0.0"));
        assert_eq!(c.window, Some(Shown::Newer(newer)));
        c.manual = true;
        c.finish(
            Ok(Release { tag: "v0.1.0".into(), name: String::new(), page: RELEASES_PAGE.into(), signed: None }),
            None,
        );
        assert!(matches!(c.window, Some(Shown::UpToDate(_))));
    }

    fn slow_offline() -> Result<String, String> {
        std::thread::sleep(std::time::Duration::from_millis(50));
        Err("PlumSpirit could not reach GitHub (offline?).".into())
    }

    #[test]
    fn a_check_runs_in_the_background_and_never_blocks() {
        let mut c = UpdateCheck::default();
        let t = std::time::Instant::now();
        c.start(true, slow_offline);
        assert!(t.elapsed() < std::time::Duration::from_millis(40), "returns at once");
        assert_eq!(c.window, Some(Shown::Checking));
        assert!(c.busy());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !c.poll(None) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(c.window, Some(Shown::Failed(_))));
        assert!(!c.busy());
    }

    #[test]
    fn the_app_never_checks_in_tests_and_help_offers_the_check() {
        use crate::app::commands::Command;
        let mut h = crate::app::test_support::Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "u".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            480,
        ));
        h.app.start_update_check();
        assert!(!h.app.update_check.busy());
        assert!(h.app.enabled(Command::CheckForUpdates));
        assert!(h.app.settings.check_updates, "on by default");
    }
}

#[cfg(test)]
mod signed_update_tests {
    use super::*;
    use crate::app::test_support::Harness;
    use crate::app::updater::{self, DOWNLOAD_PREFIX, MANIFEST_ASSET, SIGNATURE_ASSET};
    use plumspirit_engine::model::{Bpm, PlumDocument};

    /// GitHub's answer: the signed assets are found only under the repository's release downloads.
    #[test]
    fn signed_assets_are_read_from_the_release_answer() {
        let a = |n: &str, u: &str| format!(r#"{{"name":"{n}","browser_download_url":"{u}"}}"#);
        let base = format!("{DOWNLOAD_PREFIX}v1.2.0/");
        let json = format!(
            r#"{{"tag_name":"v1.2.0","name":"x","html_url":"https://github.com/gitouko/PlumSpirit/releases/tag/v1.2.0","draft":false,"prerelease":false,"assets":[{},{},{}]}}"#,
            a(MANIFEST_ASSET, &format!("{base}{MANIFEST_ASSET}")),
            a(SIGNATURE_ASSET, &format!("{base}{SIGNATURE_ASSET}")),
            a("PlumSpirit-v1.2.0-Windows-x64.zip", &format!("{base}PlumSpirit-v1.2.0-Windows-x64.zip"))
        );
        let r = parse_latest(&json).unwrap();
        assert_eq!(r.signed, Some((format!("{base}{MANIFEST_ASSET}"), format!("{base}{SIGNATURE_ASSET}"))));
        let evil = json.replace(&base, "https://evil.example/");
        assert_eq!(parse_latest(&evil).unwrap().signed, None);
        let unsigned = json.replace(SIGNATURE_ASSET, "other.txt");
        assert_eq!(parse_latest(&unsigned).unwrap().signed, None);
    }

    /// The window: Download and Install runs in the background (here, off Windows, it reports that it cannot download,
    /// and nothing changes); a staged update's Restart to Update waits for a saved project, then leaves the install to
    /// `main` and closes the window.
    #[test]
    fn download_and_install_then_restart_to_update() {
        let mut h = Harness::new(PlumDocument::new_project("u".into(), Bpm::DEFAULT, 480));
        let base = format!("{DOWNLOAD_PREFIX}v1.2.0/");
        h.app.start_staging("v1.2.0".into(), format!("{base}{MANIFEST_ASSET}"), format!("{base}{SIGNATURE_ASSET}"));
        assert!(matches!(h.app.update_check.window, Some(Shown::Installing(..))));
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.app.update_check.stage_rx.is_some() {
            h.app.poll_staging(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        match &h.app.update_check.window {
            Some(Shown::InstallFailed(e)) if cfg!(not(windows)) => {
                assert!(e.contains("Windows"), "{e}")
            }
            other => assert!(cfg!(windows), "{other:?}"),
        }
        assert!(h.app.update_check.staged.is_none());
        // A verified, staged update (as `stage` returns it).
        h.app.update_check.staged = Some(updater::Staged {
            manifest: updater::Manifest {
                version: "1.2.0".into(),
                asset_name: "P.zip".into(),
                asset_url: format!("{base}P.zip"),
                bytes: 1,
                sha256: "0".repeat(64),
                exe: "PlumSpirit.exe".into(),
                notes: String::new(),
            },
            files: vec!["PlumSpirit.exe".into()],
            exe: "PlumSpirit.exe".into(),
        });
        h.app.update_check.window = Some(Shown::Ready("1.2.0".into()));
        h.app_frame(egui::vec2(1280.0, 800.0), 1.0);
        updater::set_pending(None);
        h.app.restart_to_update(&ctx);
        let p = updater::pending().expect("pending install");
        assert_eq!(p.staged.manifest.version, "1.2.0");
        assert_eq!(p.from, current_version());
        assert!(h.app.update_check.window.is_none());
        updater::set_pending(None);
    }
}
