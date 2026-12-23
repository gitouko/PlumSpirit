//! Clipboard jobs use a read-only project snapshot. Only the UI thread
//! publishes a completed copy or commits a completed paste to history.

use std::sync::Arc;
use std::time::Instant;

use super::clip_session::AggregateHost;
use super::graphs::EventClipboard;
use super::jobs::{self, JobKind, JobOutput};
use super::track_list::{ClipIntent, MainView};
use super::{PlumSpiritApp, StatusKind};
use crate::settings::ClipboardLimits;
use plumspirit_engine::editor::interchange::{self, ClipBlock, Music, Origin, decode_controlled};
use plumspirit_engine::editor::{Clipboard, EditControl, EditError, NoteTarget, PreparedEdit, clips, note_view};
use plumspirit_engine::history::Operation;
use plumspirit_engine::midi::group_digits;
use plumspirit_engine::model::{ClipId, GraphTarget, GroupTable, PlumDocument};

#[path = "musical_clipboard_packing.rs"]
mod packing;

#[cfg(windows)]
#[path = "musical_clipboard_win.rs"]
mod native;

#[cfg(not(windows))]
mod native {
    pub fn available() -> bool {
        false
    }
    pub fn sequence() -> u32 {
        0
    }
    pub fn read() -> Result<(u32, Vec<u8>), String> {
        Err("The musical clipboard is unavailable.".into())
    }
    pub struct Memory;
    pub fn stage(_: &[u8]) -> Result<Memory, String> {
        Err("The musical clipboard is unavailable.".into())
    }
    pub fn write(_: Memory, _: &str, _: Vec<(super::Foreign, Memory)>) -> Result<u32, String> {
        Err("The musical clipboard is unavailable.".into())
    }
    pub fn foreign_available(_: super::Foreign) -> bool {
        false
    }
    pub fn read_foreign(f: super::Foreign) -> Result<Vec<u8>, String> {
        Err(format!("{} are read from the Windows clipboard only.", f.label()))
    }
}

/// Why a copy or paste the user's own limit stops was refused.
fn over_limit(what: &str, actual: &str, limit: &str) -> String {
    format!(
        "This clipboard {what} is {actual}, above your limit of {limit} ({}). Raise or switch off that limit, or use a smaller part. Nothing was changed.",
        plumspirit_engine::transform::preflight::LIMIT_SETTING
    )
}

/// Checks the notes and the musical duration of `music` against the user's clipboard limits; nothing is measured while
/// they are off. The duration runs from the first copied start to the latest end, silence included.
fn check_limits(limits: &ClipboardLimits, origin: Origin, music: &Music) -> Result<(), String> {
    if let Some(most) = limits.notes.active() {
        let notes = match music {
            Music::Notes(c) => c.len(),
            Music::Clips(b) => b.note_count(),
            Music::Controller { .. } | Music::Master(_) => 0,
        } as u64;
        if notes > most {
            return Err(over_limit("note count", &group_digits(notes), &group_digits(most)));
        }
    }
    if let Some(most) = limits.beats.active() {
        let ticks = match music {
            Music::Notes(c) => c.span(),
            Music::Clips(b) => b.span(),
            Music::Controller { clip, .. } => clip.points.last().map_or(0, |p| p.0),
            Music::Master(points) => points.last().map_or(0, |p| p.0),
        };
        // Without musical time (SMPTE) a beat is 960 ticks, as in the tools.
        let ppq = origin.division.musical_ppqn().unwrap_or(960).max(1);
        if u128::from(ticks) > u128::from(most) * u128::from(ppq) {
            return Err(over_limit(
                "duration",
                &format!("{} beats", group_digits(ticks.div_ceil(ppq))),
                &format!("{} beats", group_digits(most)),
            ));
        }
    }
    Ok(())
}

/// v1.4: other programs' note formats PlumSpirit also writes and reads on the Windows clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Foreign {
    /// Spiderweb's "Spiderweb Notes" (parity S44).
    Spiderweb = 0,
    /// Domino's own copy, "MidiPortalSequence" (parity S45).
    Domino = 1,
}

impl Foreign {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn format_name(self) -> &'static str {
        match self {
            Foreign::Spiderweb => plumspirit_engine::interop::spwnotes::CLIPBOARD_FORMAT,
            Foreign::Domino => plumspirit_engine::interop::domino_clip::CLIPBOARD_FORMAT,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Foreign::Spiderweb => "Spiderweb Notes",
            Foreign::Domino => "notes copied in Domino",
        }
    }
}

/// v1.4 (parity S44): when the clipboard holds no PlumSpirit music but Spiderweb Notes (copied in Spiderweb), they
/// paste as notes. `None` when there are none.
fn spiderweb_paste() -> Option<Result<(Origin, Clipboard), String>> {
    use plumspirit_engine::interop::spwnotes;
    if !native::foreign_available(Foreign::Spiderweb) {
        return None;
    }
    Some((|| {
        let bytes = native::read_foreign(Foreign::Spiderweb)?;
        let d = spwnotes::read(&bytes, spwnotes::Limits::default())?;
        if let Some(why) = &d.damaged {
            if d.notes.is_empty() {
                return Err(format!("The Spiderweb Notes are damaged: {why}"));
            }
        }
        spwnotes::to_clipboard(&d)
    })())
}

/// v1.4 (parity S45): notes copied in Domino (its Ctrl+C) paste as notes when the clipboard holds neither PlumSpirit
/// music nor Spiderweb Notes; Domino's tracks land on channels 1, 2, … (Domino keeps no channel). `None` when there are
/// none.
fn domino_paste(fallback_ppq: u16) -> Option<Result<(Origin, Clipboard), String>> {
    use plumspirit_engine::interop::domino_clip;
    if !native::foreign_available(Foreign::Domino) {
        return None;
    }
    Some((|| {
        let bytes = native::read_foreign(Foreign::Domino)?;
        let d = domino_clip::read(&bytes, 255, usize::MAX, 1 << 31)?;
        if d.notes.is_empty() {
            return Err("The notes copied in Domino are empty.".to_string());
        }
        domino_clip::to_clipboard(&d, fallback_ppq)
    })())
}

/// v1.4 (parity S43): a Spiderweb share code in the pasted text (copied shapes) pastes as the notes those shapes make,
/// at the paste position. `None` when the text holds no share code.
fn share_paste(
    text: Option<&str>, ppq: u32, keys: i64, most: Option<u64>,
) -> Option<Result<(Origin, Clipboard), String>> {
    let text = text?;
    plumspirit_engine::spiderweb::share::unpack(text).ok()?;
    let never = std::sync::atomic::AtomicBool::new(false);
    Some(plumspirit_engine::interop::spwb::share_to_clipboard(text, ppq, keys, most.unwrap_or(u64::MAX), &never))
}

/// V11-CB-01: the plain text published beside every musical payload. An egui program receives Ctrl+V only as a Paste
/// event, and egui-winit sends that only when the clipboard holds text; this line keeps the paste shortcut working
/// after a PlumSpirit copy (in this process or another one). Text editors paste this sentence, not the music.
pub(super) const PASTE_SHORTCUT_TEXT: &str = "PlumSpirit musical clipboard: paste it into PlumSpirit (Ctrl+V).";

/// `text` as NUL-terminated UTF-16 (the Windows text format).
pub(super) fn paste_shortcut_text_utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Tests can share a memory clipboard between two independent app harnesses.
#[derive(Clone, Default)]
pub(super) struct Backend {
    #[cfg(test)]
    mock: Option<Arc<std::sync::Mutex<MockClipboard>>>,
}

#[cfg(test)]
#[derive(Default)]
struct MockClipboard {
    sequence: u32,
    bytes: Option<Vec<u8>>,
    /// V11-CB-01: the text published with the payload.
    text: Option<String>,
    /// v1.4 (S44, S45): the other programs' formats published beside it.
    spiderweb: Option<Vec<u8>>,
    domino: Option<Vec<u8>>,
    busy: bool,
}

impl Backend {
    fn active(&self) -> bool {
        #[cfg(test)]
        if self.mock.is_some() {
            return true;
        }
        cfg!(all(windows, not(test)))
    }

    fn available(&self) -> bool {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return mock.lock().unwrap().bytes.is_some();
        }
        native::available()
    }

    fn sequence(&self) -> u32 {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return mock.lock().unwrap().sequence;
        }
        native::sequence()
    }

    fn read(&self) -> Result<(u32, Vec<u8>), String> {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let clipboard = mock.lock().unwrap();
            if clipboard.busy {
                return Err("Clipboard busy.".into());
            }
            return clipboard
                .bytes
                .clone()
                .map(|bytes| (clipboard.sequence, bytes))
                .ok_or_else(|| "No musical data.".into());
        }
        native::read()
    }

    /// Puts `bytes` where the clipboard can take them over. This copies them, so it is done on the worker;
    /// [`Backend::publish`] then costs the UI thread nothing that grows with the music.
    fn stage(&self, bytes: Vec<u8>) -> Result<Block, String> {
        #[cfg(test)]
        if self.mock.is_some() {
            return Ok(Block::Bytes(bytes));
        }
        native::stage(&bytes).map(Block::Native)
    }

    /// `extras`: other programs' formats offered beside the payload (S44, S45), best effort.
    fn publish(&self, block: Block, extras: Vec<(Foreign, Block)>) -> Result<u32, String> {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let mut clipboard = mock.lock().unwrap();
            if clipboard.busy {
                return Err("Clipboard busy.".into());
            }
            clipboard.sequence += 1;
            clipboard.bytes = block.into_bytes();
            clipboard.text = Some(PASTE_SHORTCUT_TEXT.to_string());
            (clipboard.spiderweb, clipboard.domino) = (None, None);
            for (f, block) in extras {
                match f {
                    Foreign::Spiderweb => clipboard.spiderweb = block.into_bytes(),
                    Foreign::Domino => clipboard.domino = block.into_bytes(),
                }
            }
            return Ok(clipboard.sequence);
        }
        let extras = extras.into_iter().filter_map(|(f, b)| Some((f, b.into_native()?))).collect();
        let block = block.into_native().ok_or("The musical clipboard is unavailable.")?;
        native::write(block, PASTE_SHORTCUT_TEXT, extras)
    }
}

/// A payload ready to be published.
pub(super) enum Block {
    Native(native::Memory),
    #[cfg(test)]
    Bytes(Vec<u8>),
}

impl Block {
    fn into_native(self) -> Option<native::Memory> {
        match self {
            Block::Native(m) => Some(m),
            #[cfg(test)]
            Block::Bytes(_) => None,
        }
    }

    #[cfg(test)]
    fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            Block::Native(_) => None,
            Block::Bytes(b) => Some(b),
        }
    }
}

pub(super) enum Cut {
    None,
    Notes(Operation),
    Clips(Vec<ClipId>),
}

pub(super) enum Completion {
    Copy {
        block: Block,
        /// The same notes in other programs' formats (S44 Spiderweb Notes,
        /// S45 Domino), when those formats can hold them.
        extras: Vec<(Foreign, Block)>,
        message: String,
        cut: Cut,
    },
    Paste {
        sequence: u32,
        destination: Destination,
        prepared: Paste,
    },
}

pub(super) enum Paste {
    Notes(PreparedEdit, Option<GroupTable>),
    Clips { op: Operation, first: u32, count: u32 },
    Graph(EventClipboard),
}

#[derive(PartialEq, Eq)]
pub(super) struct Destination {
    view: MainView,
    track: usize,
    conductor: bool,
    cursor: u64,
    notes: (NoteTarget, u64),
    graph_focus: bool,
    graph_slot: usize,
    graph: GraphTarget,
    channel: u8,
}

impl Destination {
    fn get(app: &PlumSpiritApp) -> Self {
        Self {
            view: app.main_view,
            track: app.active_track(),
            conductor: app.conductor_selected(),
            cursor: app.roll.cursor_tick,
            notes: app.destination_at(app.roll.cursor_tick),
            graph_focus: app.graph_focus,
            graph_slot: app.active_graph,
            graph: app.shown_target(app.active_graph),
            channel: app.graph_slot(app.active_graph).channel,
        }
    }
}

impl PlumSpiritApp {
    pub(super) fn uses_system_clipboard(&self) -> bool {
        self.clipboard_backend.active()
    }

    pub(super) fn has_musical_clipboard(&self) -> bool {
        self.uses_system_clipboard() && self.clipboard_backend.available()
    }

    fn queue_clipboard(
        &mut self, label: &'static str, defer: bool,
        work: impl FnOnce(&PlumDocument, EditControl<'_>) -> Result<Completion, String> + Send + 'static,
    ) {
        if self.job.is_some() {
            self.set_status("Wait for the current task before using the clipboard.", StatusKind::Info);
            return;
        }
        if !defer {
            let started = Instant::now();
            if let Some(result) = self.doc().map(|doc| work(doc, EditControl::default())) {
                self.finish_clipboard(result, started);
            }
            return;
        }
        let Some(doc) = self.open.as_ref().map(|o| Arc::clone(&o.doc)) else {
            return;
        };
        let id = self.next_id();
        let kind = JobKind::Clipboard { label, generation: self.doc_generation() };
        match jobs::spawn(id, kind, 0, &self.clipboard_ctx, "clipboard", move |cancel, _| {
            let result = work(&doc, EditControl { cancel: Some(cancel), progress: None });
            drop(doc);
            JobOutput::Clipboard(result)
        }) {
            Ok(job) => {
                self.job = Some(job.guard_memory(crate::platform::commit_headroom_bytes));
            }
            Err(e) => self.set_status(format!("Could not start the clipboard task ({e})."), StatusKind::Error),
        }
    }

    pub(super) fn request_musical_copy(&mut self, cut: bool) {
        if self.graph_focus {
            if let Some((anchor, clip)) = self.graph_selection_for_copy() {
                if self.copy_graph_selection(anchor, clip) && cut {
                    let before = self.open.as_ref().map(|o| o.history.current_state());
                    self.delete_graph_selection();
                    if before == self.open.as_ref().map(|o| o.history.current_state()) {
                        self.set_status("Copied the graph points. They were not cut.", StatusKind::Warning);
                    }
                }
                return;
            }
            if self.graphs.views[self.active_graph].has_point_selection(self.shown_target(self.active_graph)) {
                self.set_status("This Event Graph selection cannot be copied.", StatusKind::Warning);
                return;
            }
        }
        self.request_note_copy(cut);
    }

    pub(super) fn request_note_copy(&mut self, cut: bool) {
        if !self.uses_system_clipboard() {
            if self.copy() && cut {
                self.delete_selected();
            }
            return;
        }
        let count = self.selected_count();
        let hosts = self.aggregate_hosts();
        let cut = if cut {
            Cut::Notes(self.routed("Cut Notes", |track| Operation::DeleteSelected { track }))
        } else {
            Cut::None
        };
        let limits = self.settings.clipboard_limits;
        let backend = self.clipboard_backend.clone();
        self.queue_clipboard("Copying notes", count >= 4096, move |doc, control| {
            let (anchor, clip) =
                snapshot_notes(doc, &hosts).map_err(|e| e.user_message())?.ok_or("Select notes to copy first.")?;
            let message = format!("Copied {} note(s) to the Windows clipboard.", group_digits(clip.len() as u64));
            let origin = Origin::new(doc, anchor);
            let music = Music::Notes(clip);
            check_limits(&limits, origin, &music)?;
            // S44 / S45: Spiderweb and Domino can paste them too. A copy those formats cannot hold (too many or too
            // late notes for them) is offered to PlumSpirit alone.
            let mut foreign = Vec::new();
            if let Music::Notes(clip) = &music {
                use plumspirit_engine::interop::{domino_clip, spwnotes};
                if let Some(d) = spwnotes::from_clipboard(&origin, clip) {
                    foreign.push((Foreign::Spiderweb, spwnotes::write(&d)));
                }
                if let Some((d, _)) = domino_clip::from_clipboard(&origin, clip) {
                    foreign.push((Foreign::Domino, d));
                }
            }
            let bytes = packing::pack(origin, &music, control, limits.bytes())?;
            drop(music);
            Ok(Completion::Copy {
                block: backend.stage(bytes)?,
                extras: foreign.into_iter().filter_map(|(f, d)| Some((f, backend.stage(d).ok()?))).collect(),
                message,
                cut,
            })
        });
    }

    pub(super) fn request_clip_copy(&mut self, ids: Vec<ClipId>, cut: bool) {
        let defer = ids.len() > 16
            || self.doc().is_some_and(|doc| {
                let (notes, events) = ids.iter().filter_map(|&id| doc.clips().placement(id)).fold(
                    (0usize, 0usize),
                    |(notes, events), p| {
                        (
                            notes.saturating_add(doc.notes_of(p.content).map_or(0, |s| s.len())),
                            events.saturating_add(doc.events_of(p.content).map_or(0, |s| s.events().len())),
                        )
                    },
                );
                notes.saturating_add(events) >= 4096
            });
        let limits = self.settings.clipboard_limits;
        let backend = self.clipboard_backend.clone();
        self.queue_clipboard("Copying Clips", defer, move |doc, control| {
            let anchor = ids.iter().filter_map(|&id| doc.clips().placement(id)).map(|p| p.start).min().unwrap_or(0);
            let count = ids.len();
            let clip = clips::copy_clips(doc, &ids).map_err(|e| e.to_string())?;
            let music = Music::Clips(ClipBlock::capture(doc, &ids, clip)?);
            let origin = Origin::new(doc, anchor);
            check_limits(&limits, origin, &music)?;
            let bytes = packing::pack(origin, &music, control, limits.bytes())?;
            drop(music);
            let cut = if cut { Cut::Clips(ids) } else { Cut::None };
            Ok(Completion::Copy {
                block: backend.stage(bytes)?,
                extras: Vec::new(),
                message: format!("Copied {count} Clip(s) to the Windows clipboard."),
                cut,
            })
        });
    }

    pub(super) fn publish_music(&mut self, origin: Origin, music: &Music) -> bool {
        let limits = self.settings.clipboard_limits;
        let published = check_limits(&limits, origin, music)
            .and_then(|()| packing::pack(origin, music, EditControl::default(), limits.bytes()))
            .and_then(|bytes| self.clipboard_backend.stage(bytes))
            .and_then(|block| self.clipboard_backend.publish(block, Vec::new()));
        match published {
            Ok(sequence) => {
                self.clipboard_origin = Some((sequence, self.doc_generation()));
                true
            }
            Err(e) => {
                self.set_status(e, StatusKind::Error);
                false
            }
        }
    }

    pub(super) fn paste_music(&mut self) {
        self.request_clipboard_paste(None);
    }

    pub(super) fn request_clipboard_paste(&mut self, clips: Option<(usize, u64)>) {
        let destination = Destination::get(self);
        let own_sequence =
            self.clipboard_origin.filter(|(_, generation)| *generation == self.doc_generation()).map(|(seq, _)| seq);
        let backend = self.clipboard_backend.clone();
        let share_text = self.paste_share.take();
        let limits = self.settings.clipboard_limits;
        self.queue_clipboard("Preparing paste", true, move |doc, control| {
            let fallback_ppq = match doc.division().kind() {
                plumspirit_engine::model::TimingKind::Ppqn(p) => u16::try_from(p).unwrap_or(960),
                _ => 960,
            };
            let doc_ppq = match doc.division().kind() {
                plumspirit_engine::model::TimingKind::Ppqn(p) => p,
                _ => 960,
            };
            let keys = doc.project().keys.keys() as i64;
            let (sequence, origin, music) = match backend.read() {
                Ok((sequence, bytes)) => {
                    packing::check_packed(&bytes, limits.bytes())?;
                    let (origin, music) = decode_controlled(&packing::unpack(bytes)?, control)?;
                    (sequence, origin, music)
                }
                Err(e) => match spiderweb_paste().or_else(|| domino_paste(fallback_ppq)).or_else(|| {
                    let most = limits.notes.active();
                    share_paste(share_text.as_deref(), doc_ppq, keys, most)
                }) {
                    Some(Ok((origin, clip))) => (0, origin, Music::Notes(clip)),
                    Some(Err(why)) => return Err(why.into()),
                    None => return Err(e.into()),
                },
            };
            check_limits(&limits, origin, &music)?;
            let same_project = own_sequence == Some(sequence);
            let prepared = match (music, clips) {
                (Music::Clips(block), Some((track, at))) => Paste::Clips {
                    count: block.len() as u32,
                    op: block.prepare(doc, origin, track, at)?,
                    first: doc.clips().layout().next_clip,
                },
                (Music::Notes(mut clip), None) if !destination.graph_focus && !destination.conductor => {
                    let (target, at) = destination.notes;
                    if !same_project || origin.division != doc.division() {
                        interchange::normalize_notes(&mut clip, doc, target, origin)?;
                    }
                    if clip.has_groups() {
                        let (edit, groups) = clip.into_paste_grouped(doc, target, at).map_err(|e| e.user_message())?;
                        Paste::Notes(edit, Some(groups))
                    } else {
                        let edit = clip.into_paste(doc, target, at).map_err(|e| e.user_message())?;
                        Paste::Notes(edit, None)
                    }
                }
                (Music::Controller { mut clip, channel }, None) if !destination.conductor => {
                    if !same_project && channel != destination.channel {
                        return Err(format!(
                            "Choose MIDI channel {} in the Event Graph to paste these events.",
                            channel + 1
                        ));
                    }
                    interchange::normalize_points(&mut clip.points, origin.division, doc.division())?;
                    Paste::Graph(EventClipboard::Controller(clip))
                }
                (Music::Master(mut points), None) => {
                    interchange::normalize_points(&mut points, origin.division, doc.division())?;
                    Paste::Graph(EventClipboard::Master(points))
                }
                (other, _) => return Err(wrong_target(&other)),
            };
            Ok(Completion::Paste { sequence, destination, prepared })
        });
    }

    pub(super) fn finish_clipboard(&mut self, result: Result<Completion, String>, started: Instant) {
        match result {
            Err(e) => self.set_status(e, StatusKind::Warning),
            Ok(Completion::Copy { block, extras, message, cut }) => {
                let sequence = match self.clipboard_backend.publish(block, extras) {
                    Ok(sequence) => sequence,
                    Err(e) => {
                        self.set_status(e, StatusKind::Error);
                        return;
                    }
                };
                self.clipboard_origin = Some((sequence, self.doc_generation()));
                let before = self.open.as_ref().map(|o| o.history.current_state());
                let cut_name = match cut {
                    Cut::None => {
                        self.set_status(message, StatusKind::Info);
                        return;
                    }
                    Cut::Notes(op) => {
                        self.apply_op(op);
                        "notes"
                    }
                    Cut::Clips(ids) => {
                        self.apply_clip_intent(ClipIntent::Delete(ids));
                        "Clips"
                    }
                };
                let after = self.open.as_ref().map(|o| o.history.current_state());
                if before == after {
                    self.set_status(format!("Copied the {cut_name}. They were not cut."), StatusKind::Warning);
                } else {
                    self.set_status(format!("Cut {cut_name} to the Windows clipboard."), StatusKind::Info);
                }
            }
            Ok(Completion::Paste { sequence, destination, prepared }) => {
                if sequence != self.clipboard_backend.sequence() || destination != Destination::get(self) {
                    self.set_status("The clipboard or paste destination changed. Paste again.", StatusKind::Warning);
                    return;
                }
                match prepared {
                    Paste::Notes(edit, Some(groups)) => self.apply_grouped_paste(edit, groups, destination.cursor),
                    Paste::Notes(edit, None) => self.commit_prepared("Paste", edit, started),
                    Paste::Clips { op, first, count } => self.finish_clip_paste(op, first, count),
                    Paste::Graph(clip) => {
                        self.paste_graph_clip(clip);
                    }
                }
            }
        }
    }
}

fn wrong_target(music: &Music) -> String {
    let target = match music {
        Music::Notes(_) => "the Piano Roll note grid",
        Music::Clips(_) => "the Track List",
        Music::Controller { .. } => "the matching controller in the Event Graph",
        Music::Master(_) => "the Master Volume Event Graph",
    };
    format!("The clipboard contains {}. Paste them in {target}.", music.label())
}

pub(super) fn snapshot_notes(
    doc: &PlumDocument, hosts: &[AggregateHost],
) -> Result<Option<(u64, Clipboard)>, EditError> {
    let mut parts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for host in hosts {
        // Linked instances share their notes and are copied once.
        if !seen.insert(host.target) {
            continue;
        }
        let view = note_view(doc, host.target)?;
        let Some(bounds) = view.notes.selection_bounds() else {
            continue;
        };
        let anchor = super::clip_session::shifted(bounds.min_start, host.shift);
        if let Some(clip) = Clipboard::copy_selected_with_groups(view, &doc.project().groups)? {
            parts.push((clip, anchor));
        }
    }
    if parts.len() == 1 {
        return Ok(parts.pop().map(|(clip, anchor)| (anchor, clip)));
    }
    Ok(parts
        .iter()
        .map(|p| p.1)
        .min()
        .map(|first| (first, Clipboard::combine(parts.into_iter().map(|(clip, at)| (clip, at - first)).collect()))))
}

#[cfg(test)]
#[path = "musical_clipboard_tests.rs"]
mod tests;
