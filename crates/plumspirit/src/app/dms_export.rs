//! v1.4 (parity S45, contract §019): File ▸ Export Domino Song (.dms)… — the project written as Domino's own song file
//! on a worker (`plumspirit_engine::interop::dms_write`): the MIDI export's events, a Conductor track, one Domino track
//! per track and channel.

use super::*;
use plumspirit_engine::interop::dms_write::{DmsReport, export_dms};

impl PlumSpiritApp {
    pub(super) fn request_dms_export(&mut self, frame: &eframe::Frame) {
        let _ = frame;
        if self.dms_job.is_some() {
            self.set_status("A Domino song is already being exported.", StatusKind::Warning);
            return;
        }
        let Some(o) = &self.open else {
            return;
        };
        let doc = o.doc.clone();
        let source = match &o.source {
            DocSource::Project(p) | DocSource::Midi(p) => Some(p.clone()),
            DocSource::New => None,
        };
        let stem = source
            .as_deref()
            .and_then(Path::file_stem)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| o.name().to_string());
        let dir = source.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| self.last_dir.clone());
        #[cfg(any(windows, target_os = "macos"))]
        let path = {
            self.perf.skip_current_frame();
            files::pick_save(frame, files::FileKind::Domino, dir.as_deref(), &format!("{stem}.dms"))
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let path = dir.map(|d| d.join(format!("{stem}.dms")));
        let Some(mut path) = path else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("dms");
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.dms_job = Some(rx);
        self.set_status("Exporting the Domino song…", StatusKind::Info);
        std::thread::spawn(move || {
            let result = export_dms(&doc).and_then(|(bytes, report)| {
                let tmp = path.with_extension("dms.part");
                std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    format!("The Domino song could not be written: {e}")
                })?;
                Ok((path, report))
            });
            let _ = tx.send(result);
        });
    }

    pub(super) fn poll_dms_export(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.dms_job else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok((path, r))) => {
                self.dms_job = None;
                let mut text = format!(
                    "Exported {} note(s) on {} Domino track(s) to {}.",
                    group_digits(r.notes),
                    r.tracks,
                    files::display_name(&path)
                );
                if r.dropped_keys > 0 {
                    text += &format!(
                        " {} note(s) above key 127 were left out (Domino has 128 keys).",
                        group_digits(r.dropped_keys)
                    );
                }
                if r.inexact_tempos > 0 {
                    text += &format!(
                        " {} tempo(s) differ by a microsecond per beat in Domino.",
                        group_digits(r.inexact_tempos)
                    );
                }
                if r.long_gates > 0 {
                    text += &format!(
                        " {} note(s) are longer than Domino's longest gate (65,535): Domino shortens them if you edit them there.",
                        group_digits(r.long_gates)
                    );
                }
                let kind = if r.dropped_keys > 0 { StatusKind::Warning } else { StatusKind::Info };
                self.set_status(text, kind);
            }
            Ok(Err(e)) => {
                self.dms_job = None;
                self.set_status(e, StatusKind::Error);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.dms_job = None;
                self.set_status("The Domino song export stopped.", StatusKind::Error);
            }
        }
    }
}

/// Exposed for the app's job field.
pub(super) type DmsResult = Result<(PathBuf, DmsReport), String>;
