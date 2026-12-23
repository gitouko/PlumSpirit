//! v0.6 live features in the frame loop: the analysis index, live keyboard
//! colours, the Progressor overlay and note audition.
//!
//! Everything here reads the committed document (never a Preview) and the
//! transport position; nothing walks all notes per frame.

use super::analysis::{NotesKey, Peaks};
use super::keys::{self, KeysKey};
use super::progressor::{self, Readout, ScopeSetting, Template, Token, WindowOutcome};
use super::tasks::TaskOutcome;
use super::{PlumSpiritApp, format_clock, live_bpm};
use crate::audio::TransportState;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::analysis::Scope;
use plumspirit_engine::midi::group_digits;
use plumspirit_engine::model::NoteAttrs;
use std::time::Duration;

/// V11-AUD-01: most keys one transpose sounds (a chord, not a cluster).
pub(super) const TRANSPOSE_CHORD: usize = 16;
/// V11-AUD-01: key repeat faster than this does not sound again.
const TRANSPOSE_THROTTLE: Duration = Duration::from_millis(45);
/// V11-AUD-01: larger selections are not scanned for a chord.
const TRANSPOSE_SCAN: usize = 1_000_000;

/// Repaint interval while a background analysis build runs.
const BUILD_POLL: Duration = Duration::from_millis(100);

impl PlumSpiritApp {
    /// Live keyboard colours are shown: the feature is on and the transport
    /// has a position to describe (playing, starting or paused).
    pub(super) fn key_colors_on(&self) -> bool {
        self.settings.live_keys
            && self.open.is_some()
            && matches!(
                self.transport.state(),
                TransportState::Playing | TransportState::Seeking | TransportState::Paused
            )
    }

    /// L-G02: the tracks whose sounding notes color the keys — what the Piano Roll shows (the active track and its
    /// subtracks, plus the Onion ghosts while the Onion is on), or the chosen scope.
    pub(super) fn key_tracks(
        &self, doc: &plumspirit_engine::model::PlumDocument,
    ) -> Option<std::collections::BTreeSet<plumspirit_engine::model::TrackId>> {
        if self.settings.key_follow_roll {
            let active = (!self.conductor_selected()).then(|| self.active_track());
            Some(keys::shown_tracks(doc, active, &self.onion_ghosts()))
        } else {
            keys::scope_tracks(doc, self.settings.key_scope, self.active_track())
        }
    }

    /// The analysis scope of a scope setting for the open document.
    fn live_scope(&self, s: ScopeSetting) -> Scope {
        self.doc().and_then(|d| keys::scope_tracks(d, s, self.active_track())).map_or(Scope::Project, Scope::Tracks)
    }

    /// Per frame, before the panels: audition safety, the analysis index, the
    /// keyboard tracker and the Progressor Settings window.
    pub(super) fn update_live(&mut self, ctx: &egui::Context, dark: bool) {
        self.poll_project_releases(ctx);
        self.remember_onion();
        // Audition safety: a held key ends with the pointer, focus or a dialog.
        let focused = ctx.input(|i| i.focused);
        let lost_focus = self.audition_focus && !focused;
        self.audition_focus = focused;
        // V112-FL-AUD-01: a new note's audition is held like a key's — it ends with the press, Escape (the gesture is
        // cancelled), a tool change or any other gesture.
        let held_lost = self.audition_held.is_some()
            && (!ctx.input(|i| i.pointer.primary_down()) || !self.roll.audition_hold_active());
        if lost_focus || held_lost || self.dialog.is_some() || !self.settings.audition {
            self.audition_release_all();
        }
        if self.audition_pending.is_some() {
            self.audition_pending();
            ctx.request_repaint_after(BUILD_POLL);
        }

        let show_keys = self.key_colors_on();
        if (self.settings.progressor.enabled || show_keys || self.player_shown() || self.inspector_shown())
            && let Some(o) = &self.open
        {
            let doc = o.doc.clone();
            let generation = o.generation;
            if let Some(f) = self.analysis.sync(&doc, generation) {
                self.tasks.record(format!("Analyzed {} notes", group_digits(f.notes)), f.elapsed, TaskOutcome::Done);
            }
            if self.analysis.busy() || self.analysis.profile_pending() {
                ctx.request_repaint_after(BUILD_POLL);
            }
            if show_keys {
                let key = KeysKey {
                    notes: NotesKey::of(&doc, generation),
                    dark,
                    tracks: self.key_tracks(&doc),
                    // The roll draws the active track in subchannel colours.
                    active: (!self.conductor_selected())
                        .then(|| doc.track(self.active_track()).map(|t| t.id()))
                        .flatten(),
                    palette: crate::ui::theme::note_palette(ctx),
                    played: false,
                };
                let index = self.analysis.index().cloned();
                self.keys.update_roll_totals(
                    &doc,
                    self.analysis.corrections(),
                    index.as_deref(),
                    self.transport.position(),
                    key,
                );
            }
            // v0.9 (V09-S17): the snapshot the Player draws (taken on a
            // worker, P5). Its keyboard is read from the snapshot at the hit
            // line when drawn (v1.0-beta1 B1-0111, `player_lit`).
            if self.player_shown() && self.player.sync(&doc) {
                ctx.request_repaint_after(super::player_view::SNAPSHOT_POLL);
            }
        }
        if !show_keys {
            self.keys.clear();
        }
        // v0.9 (V09-S18): the MIDI Inspector (`docs/INSPECTOR.md`).
        self.update_inspector_window(ctx);
        // v1.0-Launch L-E01: the selection charts.
        self.update_selection_charts_window(ctx);

        self.update_player_window(ctx);
        if self.progressor_window.is_some() {
            match progressor::settings_window(ctx, &mut self.settings.progressor) {
                WindowOutcome::Open => {}
                WindowOutcome::Ok => {
                    self.progressor_window = None;
                    self.save_settings();
                }
                WindowOutcome::Cancel => {
                    if let Some(w) = self.progressor_window.take() {
                        self.settings.progressor = w.original;
                    }
                }
            }
        }
        if self.selection_window.is_some() {
            let ps = &mut self.settings.progressor;
            match super::selection_stats::settings_window(
                ctx, &mut ps.selection_template, &mut self.settings.selection_analytics, &mut ps.selection_collapsed,
            ) {
                WindowOutcome::Open => {}
                WindowOutcome::Ok => {
                    self.selection_window = None;
                    self.save_settings();
                }
                WindowOutcome::Cancel => {
                    if let Some((t, on, compact)) = self.selection_window.take() {
                        self.settings.progressor.selection_template = t;
                        self.settings.selection_analytics = on;
                        self.settings.progressor.selection_collapsed = compact;
                    }
                }
            }
        }
    }

    /// The Progressor text for the current position and whether it describes an earlier version of the notes (an update
    /// is running). `None`: off, no document, or nothing analysed yet.
    pub(super) fn progressor_text(&mut self) -> Option<(String, bool)> {
        if !self.settings.progressor.enabled || self.open.is_none() {
            return None;
        }
        let src = &self.settings.progressor.template;
        if self.progressor_template.as_ref().is_none_or(|(s, _)| s != src) {
            self.progressor_template = Some((src.clone(), Template::parse(src)));
        }
        let (window, so_far, needs_measure, needs_bpm) = {
            let t = &self.progressor_template.as_ref()?.1;
            (
                t.uses(|k| k == Token::PeakPoly1s),
                t.uses(Token::needs_peaks),
                t.uses(|k| k == Token::Measure),
                t.uses(|k| k == Token::Bpm),
            )
        };
        let scope = self.live_scope(self.settings.progressor.scope);
        // Stopped: the transport cursor; playing / paused: the playhead.
        let tick = self.transport.position();
        let window_ns = self.settings.progressor.window_ns();
        let snap = self.analysis.query(tick, &scope, window_ns, Peaks { window, so_far })?;
        let m = &snap.metrics;
        let measure = if needs_measure {
            self.meter_map().map_or_else(|| group_digits(m.tick), |mm| mm.format_position(m.tick))
        } else {
            String::new()
        };
        let bpm = match (needs_bpm, self.doc()) {
            (true, Some(d)) => live_bpm(d, m.tick, self.settings.speed).0,
            _ => String::new(),
        };
        let readout = Readout {
            notes: m.notes_passed,
            total: m.total_notes,
            nps: m.nps,
            poly: m.poly,
            pps: m.pps,
            peak_nps: snap.peak_nps,
            peak_poly: snap.peak_poly,
            peak_poly_1s: snap.peak_poly_1s,
            time: format_clock(m.nanos as f64 / 1e9),
            tick: m.tick,
            measure,
            bpm,
            scope: self.settings.progressor.scope.short(),
        };
        let t = &self.progressor_template.as_ref()?.1;
        Some((progressor::render_text(t, &readout, &self.settings.progressor), snap.stale))
    }

    // ------------------------------------------------------------- audition

    /// Ends every audition note (focus lost, dialog, project change, off).
    pub(super) fn audition_release_all(&mut self) {
        self.audition_held = None;
        self.audition_pending = None;
        self.transport.audition_all_off();
    }

    /// An audition asked for while the SoundFont was loading: played once it
    /// is ready (a key only while it is still held).
    fn audition_pending(&mut self) {
        let Some((pitch, tick, hold)) = self.audition_pending else {
            return;
        };
        if self.transport.loading_soundfont().is_some() {
            return;
        }
        self.audition_pending = None;
        match hold {
            Some(h) => {
                self.audition_start(pitch, tick, Some(h));
            }
            // A delayed SoundFont: only while the key / new note is still
            // held — never an unexpected note after the release.
            None if self.roll.audition_hold_active() => {
                let p = self.roll.audition_hold_pitch().unwrap_or(pitch);
                if let Some(ch) = self.audition_start(p, self.transport.position(), None) {
                    self.audition_held = Some((ch, p));
                }
            }
            None => {}
        }
    }

    /// A piano key was pressed (`Some`), glided to another key, or released.
    pub(super) fn audition_key(&mut self, pitch: Option<u8>) {
        if let Some((ch, key)) = self.audition_held {
            if Some(key) == pitch {
                return;
            }
            self.audition_held = None;
            self.transport.audition_off(ch, key);
        }
        let Some(p) = pitch else {
            return;
        };
        let tick = self.transport.position();
        if let Some(ch) = self.audition_start(p, tick, None) {
            self.audition_held = Some((ch, p));
        }
    }

    /// V11-AUD-01 (DOCX p.2): after a transpose in the Piano Roll the selected notes sound again at their new keys — up
    /// to [`TRANSPOSE_CHORD`] distinct keys (the earliest notes first), each for the placed-note length, on its own
    /// channel and velocity. The previous chord is ended first and key repeat is throttled, so voices never pile up or
    /// hang (every note is timed by the audio engine).
    pub(super) fn audition_transposed(&mut self) {
        if !self.settings.audition || !self.settings.audition_on_transpose {
            return;
        }
        let now = std::time::Instant::now();
        if self.transpose_audition.as_ref().is_some_and(|(t, _)| now.duration_since(*t) < TRANSPOSE_THROTTLE) {
            return;
        }
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            return;
        };
        let mut chord: Vec<(u8, u8, u8, u64)> = Vec::new();
        for t in self.selection_targets() {
            let Ok(v) = plumspirit_engine::editor::note_view(&doc, t) else {
                continue;
            };
            let n = v.notes;
            if n.selected_count() == 0 || n.selected_count() > TRANSPOSE_SCAN {
                continue;
            }
            n.for_each_selected(|nv| {
                if chord.len() >= TRANSPOSE_CHORD {
                    return;
                }
                let (ch, key) = (nv.attrs.channel(), nv.attrs.pitch());
                if !chord.iter().any(|c| (c.0, c.1) == (ch, key)) {
                    chord.push((ch, key, nv.attrs.velocity(), nv.start_tick));
                }
            });
        }
        if chord.is_empty() {
            return;
        }
        self.transport.audition_all_off();
        self.audition_held = None;
        let hold = Duration::from_millis(u64::from(self.settings.audition_ms));
        let ti = self.active_track();
        let generation = self.doc_generation();
        if let Some(p) = self.effective_soundfont()
            && !self.transport.has_soundfont_for(&p)
        {
            self.transport.load_soundfont(p);
        }
        for &(ch, key, vel, tick) in &chord {
            let song = self.to_song(tick);
            if let Err(e) = self.transport.audition_on(&doc, generation, ti, ch, key, vel, song, Some(hold)) {
                if !self.audition_warned {
                    self.audition_warned = true;
                    self.set_status(e, StatusKind::Warning);
                }
                break;
            }
        }
        self.transpose_audition = Some((now, chord.iter().map(|c| (c.0, c.1)).collect()));
    }

    /// A new note is being placed (V112-FL-AUD-01): its pitch sounds for as long as the primary button is held — like a
    /// piano key — on the channel, instrument and velocity new notes get; [`Self::update_live`] ends it with the press.
    /// (v1.1.1 played a fixed `audition_ms` blip.)
    pub(super) fn audition_note(&mut self, pitch: u8, tick: u64) {
        if let Some((ch, key)) = self.audition_held.take() {
            self.transport.audition_off(ch, key);
        }
        if let Some(ch) = self.audition_start(pitch, tick, None) {
            self.audition_held = Some((ch, pitch));
        }
    }

    /// Starts an audition note on the channel new notes of the active track / subchannel get, with the instrument at
    /// `tick`. Returns that channel. The SoundFont is loaded on demand (like the first Play); the note then sounds when
    /// it is ready (see [`PlumSpiritApp::audition_pending`]).
    fn audition_start(&mut self, pitch: u8, tick: u64, hold: Option<Duration>) -> Option<u8> {
        if !self.settings.audition {
            return None;
        }
        self.audition_pending = None;
        if let Some(p) = self.effective_soundfont()
            && !self.transport.has_soundfont_for(&p)
        {
            self.transport.load_soundfont(p);
        }
        if self.transport.loading_soundfont().is_some() {
            // Sounds when the SoundFont is ready (a held key only if still held).
            self.audition_pending = Some((pitch, tick, hold));
            return None;
        }
        let ti = self.active_track();
        let doc = self.open.as_ref()?.doc.clone();
        let generation = self.doc_generation();
        let channel = match self.active_sub_of(ti) {
            Some(sc) => sc.midi_channel,
            None => doc.track(ti).map_or(0, |t| t.props().default_channel),
        };
        let velocity = NoteAttrs::default_for_pitch(pitch).map_or(100, NoteAttrs::velocity);
        match self.transport.audition_on(&doc, generation, ti, channel, pitch, velocity, tick, hold) {
            Ok(()) => Some(channel),
            Err(e) => {
                if !self.audition_warned {
                    self.audition_warned = true;
                    self.set_status(e, StatusKind::Warning);
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod transpose_audition_tests {
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use crate::piano_roll::RollAction;
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

    fn song(n: u64) -> PlumDocument {
        let mut d = PlumDocument::new_project("aud".into(), Bpm::DEFAULT, 960);
        let notes: Vec<NoteRecord> = (0..n)
            .map(|k| {
                let a =
                    NoteAttrs::new(48 + (k % 40) as u8, 70 + (k % 50) as u8, (k % 3) as u8, 0, NoteOffKind::NoteOff)
                        .unwrap();
                NoteRecord::new(k * 120, 240, a)
            })
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&notes, false).unwrap();
        d
    }

    fn roll(h: &mut Harness, a: RollAction) {
        let ctx = h.ctx.clone();
        h.app.apply_roll_actions(vec![a], &ctx);
    }

    fn chord(h: &Harness) -> Vec<(u8, u8)> {
        h.app.transpose_audition.as_ref().map(|(_, c)| c.clone()).unwrap_or_default()
    }

    /// V11-AUD-01 (DOCX p.2): every transpose sounds the selected notes at their new keys; a chord is bounded, key
    /// repeat is throttled, and the setting (or Note Audition) turns it off.
    #[test]
    fn a_transposed_selection_sounds_again_bounded_and_throttled() {
        let mut h = Harness::new(song(3));
        h.app.main_view = crate::app::track_list::MainView::PianoRoll;
        assert!(h.app.settings.audition_on_transpose, "on by default");
        assert!(h.command(Command::SelectAll));
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: 1 });
        // Keys 49, 50, 51 on channels 0, 1, 2.
        assert_eq!(chord(&h), vec![(0, 49), (1, 50), (2, 51)]);
        // A second transpose at once (key repeat) is throttled …
        let at = h.app.transpose_audition.as_ref().unwrap().0;
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: 1 });
        assert_eq!(h.app.transpose_audition.as_ref().unwrap().0, at);
        // … and sounds once the throttle has passed.
        std::thread::sleep(std::time::Duration::from_millis(60));
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: -12 });
        assert_eq!(chord(&h), vec![(0, 38), (1, 39), (2, 40)]);
        // A move in time only is not a transpose.
        h.app.transpose_audition = None;
        roll(&mut h, RollAction::MoveSelected { dt: 480, dp: 0 });
        assert!(h.app.transpose_audition.is_none());
        // Off (either setting): silent.
        assert!(h.command(Command::ToggleAuditionOnTranspose));
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: 1 });
        assert!(h.app.transpose_audition.is_none());
        assert!(h.command(Command::ToggleAuditionOnTranspose));
        assert!(h.command(Command::ToggleAudition));
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: 1 });
        assert!(h.app.transpose_audition.is_none());
    }

    #[test]
    fn a_large_selection_sounds_at_most_one_bounded_chord() {
        let mut h = Harness::new(song(500));
        h.app.main_view = crate::app::track_list::MainView::PianoRoll;
        assert!(h.command(Command::SelectAll));
        roll(&mut h, RollAction::MoveSelected { dt: 0, dp: 2 });
        let c = chord(&h);
        assert_eq!(c.len(), super::TRANSPOSE_CHORD);
        // The earliest notes, each (channel, key) once.
        assert_eq!(c[0], (0, 50));
        let mut u = c.clone();
        u.sort_unstable();
        u.dedup();
        assert_eq!(u.len(), c.len());
    }
}

#[cfg(test)]
mod v112_held_audition_tests {
    //! V112-FL-AUD-01 through real frames with a headless audio engine: a new note's pitch sounds while the button is
    //! held and stops on release; pressing an existing note (move) never auditions.
    use crate::app::test_support::Harness;
    use crate::audio::Transport;
    use crate::audio::engine::AudioEngine;
    use crate::audio::soundfont::{LoadedSoundFont, tests::tiny_sf2};
    use crate::piano_roll::Tool;
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
    use std::sync::Arc;

    const SIZE: egui::Vec2 = egui::vec2(1400.0, 860.0);

    fn harness(with_note: bool) -> Harness {
        let d = PlumDocument::new_project("aud".into(), Bpm::DEFAULT, 960);
        let mut h = Harness::new(d);
        let font = Arc::new(rustysynth::SoundFont::new(&mut &tiny_sf2()[..]).unwrap());
        h.app.transport = Transport::for_test(
            AudioEngine::headless(48_000),
            LoadedSoundFont {
                path: "tiny.sf2".into(),
                font,
                file_bytes: 0,
                sample_bytes: 0,
                presets: 1,
                name: "tiny".into(),
            },
        );
        h.app.settings.audition = true;
        h.app.settings.soundfont = None;
        h.app_frame(SIZE, 1.0);
        // A Pattern to draw into (B2-F15: a track without a clip is locked).
        h.set_track(0);
        assert!(h.command(crate::app::commands::Command::NewPattern));
        let id = h.app.pattern_bar.selected.expect("a new pattern");
        h.app.open_pattern(id);
        h.app.pattern_bar.brush = false;
        h.app.main_view = crate::app::track_list::MainView::PianoRoll;
        h.app.roll.tool = Tool::Draw;
        if with_note {
            let ctx = h.ctx.clone();
            h.app.apply_roll_actions(
                vec![crate::piano_roll::RollAction::InsertNote(NoteRecord::new(
                    0,
                    1_920,
                    NoteAttrs::new(60, 100, 0, 0, NoteOffKind::NoteOff).unwrap(),
                ))],
                &ctx,
            );
            h.app.transport.audition_all_off();
            h.app.audition_held = None;
        }
        h.app_frame(SIZE, 1.0);
        h
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_new_notes_pitch_sounds_while_held_and_stops_on_release() {
        let mut h = harness(false);
        let r = h.app.roll.notes_rect().expect("the roll was drawn");
        let at = r.center();
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(at)]);
        h.app_frame_events(SIZE, 1.0, vec![button(at, true)]);
        assert!(
            h.app.roll.audition_hold_active(),
            "a new note is being placed: view {:?} rect {r:?} lock {:?} status {}",
            h.app.main_view,
            h.app.note_lock(),
            h.status()
        );
        let held = h.app.transport.held_auditions().to_vec();
        assert_eq!(held.len(), 1, "its pitch sounds: {held:?}");
        // Still held a few frames later (and while dragging its length).
        for k in 1..=3 {
            let p = at + egui::vec2(15.0 * k as f32, 0.0);
            h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(p)]);
            assert_eq!(h.app.transport.held_auditions(), &held[..], "held during the press");
        }
        // Release: the note is placed and the sound ends at once.
        let end = at + egui::vec2(45.0, 0.0);
        h.app_frame_events(SIZE, 1.0, vec![button(end, false)]);
        h.app_frame(SIZE, 1.0);
        assert!(h.app.transport.held_auditions().is_empty(), "released");
        assert!(h.app.audition_held.is_none());
        let placed: usize = h.doc().clips().contents().iter().map(|c| c.notes.len()).sum();
        assert_eq!(placed, 1, "the note was placed in the pattern");
    }

    #[test]
    fn escape_ends_a_new_notes_audition_and_pressing_an_existing_note_is_silent() {
        let mut h = harness(false);
        let at = h.app.roll.notes_rect().unwrap().center();
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(at)]);
        h.app_frame_events(SIZE, 1.0, vec![button(at, true)]);
        assert_eq!(h.app.transport.held_auditions().len(), 1);
        h.app_frame_events(
            SIZE,
            1.0,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        h.app_frame(SIZE, 1.0);
        assert!(h.app.transport.held_auditions().is_empty(), "Escape ends it");
        h.app_frame_events(SIZE, 1.0, vec![button(at, false)]);

        // An existing (long) note under the pointer: a press moves it, silently.
        let mut h = harness(true);
        let r = h.app.roll.notes_rect().unwrap();
        let mut note = h.app.roll.screen_pos(0, 60).expect("drawn");
        note.x = note.x.max(r.left()) + 20.0;
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(note)]);
        h.app_frame_events(SIZE, 1.0, vec![button(note, true)]);
        assert!(!h.app.roll.audition_hold_active(), "a press on a note moves it");
        assert!(h.app.transport.held_auditions().is_empty(), "moving a note is silent");
        h.app_frame_events(SIZE, 1.0, vec![button(note, false)]);
        h.app_frame(SIZE, 1.0);
        assert!(h.app.transport.held_auditions().is_empty());
    }
}
