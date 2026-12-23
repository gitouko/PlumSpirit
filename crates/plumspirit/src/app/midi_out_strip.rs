//! v1.1.2 V112-FL-CHN-01 — "MIDI Out" at the top of the Piano Roll while a Pattern or clip is open (contract §009,
//! Walkthrough A step 4): where new notes go, in one line —
//!
//! *Track · Subchannel #N · Channel 1–16 · Instrument · Output*
//!
//! * **Channel**: the MIDI channel of the active subchannel, the one new notes (and the piano-key preview) get.
//!   Changing it is one undo step (`Operation::EditSubchannel`, existing notes keep their channel). Channel 10 is
//!   labelled as the General MIDI drum channel, never chosen for you.
//! * **Instrument…**: the existing Instrument window (General MIDI program, optional bank) for that channel — a Program
//!   Change the internal synthesizer, MIDI outputs and MIDI export all use.
//! * **Output**: the playback route in force — the Internal SoundFont (and its file) or an external MIDI output and its
//!   state. Opens Settings → Playback. An unavailable device is said, never blocks editing, and nothing suggests that
//!   FL plugins or samples are loaded.

use super::PlumSpiritApp;
use super::commands::Command;
use crate::audio::midi_out::{OutputHealth, OutputTarget};
use crate::ui::theme::Palette;
use plumspirit_engine::editor::controllers::instrument_at;
use plumspirit_engine::history::Operation;

/// Height of the strip.
pub const HEIGHT: f32 = 26.0;

/// What the strip shows (computed once per frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiOutView {
    pub track: usize,
    pub track_name: String,
    /// Shown number (id + 1) and MIDI channel 0–15 of the active subchannel.
    pub sub_number: u64,
    pub channel: u8,
    pub instrument: String,
    pub output: String,
    /// Output problem to show (a device that cannot open, …).
    pub warning: Option<String>,
}

/// "Channel 10 (GM drums)".
pub fn channel_label(ch: u8) -> String {
    if ch == 9 { "10 (GM drums)".to_owned() } else { format!("{}", u32::from(ch) + 1) }
}

/// What the strip asks for.
pub enum StripAction {
    Channel(u8),
    Command(Command),
}

impl PlumSpiritApp {
    /// The strip's content: only while a Pattern / clip is open on a regular track (not the Conductor).
    pub(super) fn midi_out_view(&self) -> Option<MidiOutView> {
        self.session_placement()?;
        if self.conductor_selected() {
            return None;
        }
        let track = self.edit_target().host_track();
        let doc = self.doc()?;
        let t = doc.track(track)?;
        let sub = self.active_sub_of(track)?;
        let at = self.session_placement().map_or(0, |p| p.start);
        let instrument = match instrument_at(&t.events, sub.midi_channel, at) {
            Some((p, _, _)) => super::instrument::program_label(p),
            None if sub.midi_channel == 9 => "Drum kit (channel 10, no Program Change)".to_owned(),
            None => format!("{} (default)", super::instrument::program_label(0)),
        };
        let status = self.transport.output_status();
        let (output, warning) = match &status.target {
            OutputTarget::Internal => {
                let sf =
                    self.effective_soundfont().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
                (
                    match sf {
                        Some(n) => format!("Internal SoundFont ({n})"),
                        None => "Internal SoundFont (none chosen: the built-in sound)".to_owned(),
                    },
                    None,
                )
            }
            other => {
                let w = match &status.health {
                    OutputHealth::Unavailable(e) => Some(format!("Unavailable: {e}")),
                    OutputHealth::Failed(e) => Some(format!("Failed: {e}")),
                    _ => None,
                };
                (format!("External MIDI: {}", other.label()), w)
            }
        };
        Some(MidiOutView {
            track,
            track_name: t.display_name(track),
            sub_number: u64::from(sub.id.0) + 1,
            channel: sub.midi_channel,
            instrument,
            output,
            warning,
        })
    }

    /// Draws the strip in `rect`; returns what was asked.
    pub(super) fn midi_out_strip(
        ui: &mut egui::Ui, rect: egui::Rect, v: &MidiOutView, pal: &Palette,
    ) -> Option<StripAction> {
        let mut act = None;
        ui.painter().rect_filled(rect, 0.0, pal.panel_bg);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, pal.panel_border));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(6.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.label(egui::RichText::new("MIDI Out").strong())
            .on_hover_text("Where new notes of this pattern / clip go. PlumSpirit plays MIDI through its SoundFont synthesizer or a MIDI output; FL Studio plugins and samples are not loaded.");
        ui.label(egui::RichText::new(format!("{} · Subchannel #{}", v.track_name, v.sub_number)).color(pal.text_weak));
        ui.separator();
        ui.label("Channel");
        let mut ch = v.channel;
        egui::ComboBox::from_id_salt("v112_midi_out_channel")
            .selected_text(channel_label(ch))
            .width(96.0)
            .show_ui(ui, |ui| {
                for c in 0..16u8 {
                    ui.selectable_value(&mut ch, c, channel_label(c));
                }
            })
            .response
            .on_hover_text("The MIDI channel of the active subchannel: new notes and the piano-key preview use it (one undo step; existing notes keep theirs)");
        if ch != v.channel {
            act = Some(StripAction::Channel(ch));
        }
        if ui
            .button(&v.instrument)
            .on_hover_text("Instrument… — the General MIDI program (and bank) of this channel: a Program Change the synthesizer, MIDI outputs and export use")
            .clicked()
        {
            act = Some(StripAction::Command(Command::Instrument));
        }
        ui.separator();
        let out = ui
            .button(egui::RichText::new(&v.output).color(if v.warning.is_some() { pal.warning } else { pal.text }))
            .on_hover_text(match &v.warning {
                Some(w) => format!("{w}. Editing works as usual; choose another output in Settings → Playback."),
                None => "The playback output (Settings → Playback)".to_owned(),
            });
        if out.clicked() {
            act = Some(StripAction::Command(Command::OpenSettings));
        }
        act
    }

    /// Runs the strip's request (after the frame released the document).
    pub(super) fn run_midi_out_action(&mut self, a: StripAction, v: &MidiOutView) {
        match a {
            StripAction::Channel(ch) => {
                let Some(mut sub) = self.active_sub_of(v.track) else {
                    return;
                };
                sub.midi_channel = ch;
                if self.apply_op(Operation::EditSubchannel { track: v.track, sub, move_notes: false }).is_some() {
                    self.set_status(
                        format!("New notes on Subchannel #{} use MIDI channel {}.", v.sub_number, channel_label(ch)),
                        crate::ui::status_bar::StatusKind::Info,
                    );
                }
            }
            StripAction::Command(Command::OpenSettings) => {
                self.settings_window.open = true;
                self.settings_window.show_section(super::settings_window::Section::Playback);
            }
            // Other commands run through the frame's command (the caller).
            StripAction::Command(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MidiOutView, StripAction, channel_label};
    use crate::app::commands::Command;
    use crate::app::dialogs::Dialog;
    use crate::app::test_support::Harness;
    use crate::app::track_list::MainView;
    use crate::audio::midi_out::OutputTarget;
    use crate::piano_roll::Tool;
    use plumspirit_engine::model::{Bpm, PlumDocument};

    const SIZE: egui::Vec2 = egui::vec2(1400.0, 860.0);

    /// Walkthrough A step 4: a blank project's first pattern, opened.
    fn pattern_open() -> Harness {
        let d = PlumDocument::new_project("chn".into(), Bpm::DEFAULT, 960);
        let mut h = Harness::new(d);
        h.app_frame(SIZE, 1.0);
        h.set_track(0);
        assert!(h.command(Command::NewPattern));
        let id = h.app.pattern_bar.selected.unwrap();
        h.app.open_pattern(id);
        h.app.pattern_bar.brush = false;
        h.app.main_view = MainView::PianoRoll;
        h.app_frame(SIZE, 1.0);
        h
    }

    fn view(h: &Harness) -> MidiOutView {
        h.app.midi_out_view().expect("the strip shows while a pattern is open")
    }

    /// Draws a note `row` rows above the middle (each call its own row).
    fn draw_note(h: &mut Harness, row: f32) -> u8 {
        h.app.roll.tool = Tool::Draw;
        let rh = h.app.roll.view.pitch.row_height as f32;
        let at = h.app.roll.notes_rect().unwrap().center() - egui::vec2(0.0, rh * 2.0 * row);
        let b = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(at)]);
        h.app_frame_events(SIZE, 1.0, vec![b(true)]);
        h.app_frame_events(SIZE, 1.0, vec![b(false)]);
        h.app_frame(SIZE, 1.0);
        let c = &h.doc().clips().contents()[0];
        let pitch = h.app.roll.view.pitch.y_to_pitch(f64::from(at.y - h.app.roll.notes_rect().unwrap().top()));
        let n = c.notes.iter().find(|n| Some(n.attrs.pitch()) == pitch).expect("a note was drawn on that row");
        n.attrs.channel()
    }

    #[test]
    fn the_strip_says_where_new_notes_go_and_the_channel_is_chosen_there() {
        let mut h = pattern_open();
        let v = view(&h);
        assert_eq!(v.channel, 0);
        assert_eq!(v.sub_number, 1);
        assert!(v.instrument.contains("Acoustic Grand Piano"), "{}", v.instrument);
        assert!(v.output.starts_with("Internal SoundFont"), "{}", v.output);
        assert_eq!(draw_note(&mut h, 0.0), 0, "channel 1 by default (no forced drums)");
        // Channel 10 for new notes: one undo step; drawn notes use it.
        h.app.run_midi_out_action(StripAction::Channel(9), &v);
        assert_eq!(view(&h).channel, 9);
        assert!(view(&h).instrument.starts_with("Drum kit"));
        assert_eq!(draw_note(&mut h, 1.0), 9);
        let c = &h.doc().clips().contents()[0];
        assert_eq!(c.notes.len(), 2);
        assert!(c.notes.iter().any(|n| n.attrs.channel() == 0), "existing notes keep theirs");
        assert!(h.command(Command::Undo), "the note");
        assert!(h.command(Command::Undo), "the channel");
        assert_eq!(view(&h).channel, 0);
        assert_eq!(channel_label(9), "10 (GM drums)");
        assert_eq!(channel_label(0), "1");
    }

    #[test]
    fn instrument_opens_for_the_strips_channel_and_exports_a_program_change() {
        let mut h = pattern_open();
        let v = view(&h);
        h.app.run_midi_out_action(StripAction::Channel(3), &v);
        assert!(h.command(Command::Instrument));
        let Some(Dialog::Instrument(d)) = h.app.dialog.as_mut() else {
            panic!("the Instrument window");
        };
        assert_eq!(d.channel, 3, "the strip's channel");
        d.program = 40; // 041 Violin
        h.app.apply_instrument().unwrap();
        h.app.dialog = None;
        assert!(view(&h).instrument.contains("Violin"), "{}", view(&h).instrument);
        draw_note(&mut h, 0.0);
        let bytes = plumspirit_engine::midi::export_to_bytes(h.doc()).unwrap();
        assert!(bytes.windows(2).any(|w| w == [0xC3, 40]), "Program Change on channel 4 in the export");
        assert!(bytes.windows(1).any(|w| w[0] == 0x93), "the note on channel 4");
    }

    #[test]
    fn an_external_output_is_named_and_never_blocks_editing() {
        let mut h = pattern_open();
        h.app.transport.set_default_output(OutputTarget::Device("No Such Synth".into()));
        let v = view(&h);
        assert!(v.output.starts_with("External MIDI"), "{}", v.output);
        assert!(v.output.contains("No Such Synth"));
        assert_eq!(draw_note(&mut h, 0.0), 0, "editing works without the device");
        // A track without any clip (the roll is locked): no strip.
        let d = PlumDocument::new_project("none".into(), Bpm::DEFAULT, 960);
        let mut h = Harness::new(d);
        h.app.main_view = MainView::PianoRoll;
        h.app_frame(SIZE, 1.0);
        assert!(h.app.midi_out_view().is_none());
    }
}
