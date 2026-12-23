# Tempo, Time Signatures and Markers

Every project has exactly one **Conductor**. It holds the tempo map, the time signatures
and the markers. Tempo is global: it applies to the whole song and every track.

Click **Conductor** at the top of the track panel (or {cmd:SelectConductor}): the lane
under the Piano Roll becomes the BPM lane. The Conductor has no notes of its own; to see the
music while you edit the tempo, turn on Onion Skin ({cmd:ToggleOnion}): the tracks are drawn
in their own colors. The Conductor belongs to the whole song, so Previous, Next and All Other
Tracks all show every track there; Specific Tracks shows the tracks you chose.

During playback the Conductor's Piano Roll always follows the song itself, from start to end,
whatever track or clip you were editing before. (A track's Piano Roll shows the pattern it is
editing: there the playhead jumps back to the pattern each time one of its copies plays.)

## Tempo

* Click in the BPM lane to add a tempo point, drag to move it, double-click to type an exact
  BPM. Right-click a point for **Step** (holds until the next point) or **Linear** (ramps
  to it).
* {cmd:AddTempoChange} adds one at the edit cursor; the transport's Tempo field edits the
  first tempo.
* Tempos are exact decimals between 3.5762788 and 60,000,000 BPM. A MIDI file stores whole
  microseconds per quarter note; when Export has to round, it says how.

## Time signatures

{cmd:AddTimeSignature} or right-click the ruler → **Add Time Signature Here…**: beats per bar
and the beat note (1, 2, 4 … 128). Double-click its label on the ruler to edit,
right-click to delete. The grid, bar numbers and {cmd:PreviousMeasure} / {cmd:NextMeasure}
follow every change.

## Key signatures

{cmd:AddKeySignature}: a key (seven flats … seven sharps) and major or minor at a position (snapped
to its bar). One at the same position replaces it; the dialog lists the song's key signatures and
**Remove** takes out the one at the position. They are MIDI key signature events: kept in the
project and written to the exported file (Spiderweb's Conductor key signatures).

## Markers and chapters

{cmd:AddMarker}, or double-click the band above the ruler: a title, and **Point** or
**Chapter** (with an end). Click a marker to go there, drag it to move it, drag a chapter's
edges to change its range, double-click to edit.

## Master Volume and playing time

**Master Volume** (an Event Graph can show it) scales the whole mix and is exported as a
Universal SysEx Master Volume message. {cmd:PlayingTime} shows the song's length, the time
to the playhead, the selection and a loop, following every tempo step and ramp.

SMPTE-timed MIDI files have no tempo or bars; Format 2 files keep their tempo inside each
sequence.

## Visual BPM Manipulation (Experimental, v1.4)

**Song ▸ Visual BPM Manipulation** gives the song a new tempo curve while every note keeps
its time: the grid stretches under the music. Draw the curve over the song's seconds (drag
points, double-click to add, or edit the table), pick a preset, choose the PPQN (**Auto
(1 ms)** picks a resolution for native tick rounding at the slowest tempo) and press **Preview**. The report
lists what moves, the worst timing error of any event and of any note length, the error
distribution, and the error a MIDI file export would have (MIDI tempos are whole
microseconds and ramps are written as steps). **Apply** requires verified timing within 1 ms
for both the native plan and its MIDI export clock. For a higher native PPQN or a larger measured
error, choose **Allow an approximate result**. One Undo restores the previous grid exactly.

To confine the tempo edit to part of a song, select time on the ruler and click
**Use time selection**. The curve then uses seconds from the selection start.
The original tempo resumes after the edited span, and the preview reports its
new tick range. Use the project's PPQN for this mode. If a ramp enters the
selection, keep its boundary BPM at the first point. A ramp reaching the end
must match the resumed BPM there. **Use whole song** returns to the full curve.

**Song ▸ Change Visual Time Signature…** gives whole bars a new time signature, each old bar
becoming one new bar (Spiderweb's Change visual time signature). Pick the bars (the time
selection or the cursor's bar to start with) and the new signature, then **Preview** and
**Apply**: the bars' notes stretch and their tempo scales by the same factor (4/4 at 100 BPM →
6/4 at 150 BPM), so the song sounds exactly the same; the old signature and tempo come back
after the bars and everything after moves along. Bars of different lengths each get their own
factor. A tempo ramp across the first or last bar line (or where the factor changes) can't keep
its sound and is refused. One Undo restores everything.

**Follow the melody (tempo jumps)** makes the curve for you (Spiderweb's Melody, its "Keep the
audio" way): the tempo jumps at each note start of the active track (or at the top note of all
tracks, or every step with no melody). Notes shorter than the length you pick are skipped,
and after a rest longer than the beats you set the tempo goes back to normal. Between two jumps
the tempo can **Burst** (from the first BPM up to the second, into the next jump), **Jump** (the
first BPM, back to normal halfway), go **Up–down** (the two BPMs in turns) or be **Random**
between them. **Higher notes jump further** scales each jump by its note's key; **Strength** (grow, fade,
swell or dip from the first jump to the last) scales them over time. **Make the
curve**, then Preview and Apply as usual: the notes keep their time.

**Way: A catch-up after each jump** (Spiderweb's other way) writes the jumps straight into the
Conductor instead (**Write the tempo jumps**, one Undo step): each gap holds the jump's tempo
for the share you set, then catches up so the next jump is heard exactly on time; the notes
keep their ticks, so the ones between jumps come earlier or later. **Catch up** picks the
catch-up's shape: Flat (one BPM), Ease (fast, then slow), Rise (slow, then fast) or Ramp (up and
back down; written as 16 held steps), each still landing the next jump on time. Gaps too short
or too slow to catch up keep their tempo; it needs a held tempo (no ramps) where the melody plays.

Curve-written Automation lanes move with the events they wrote: every point keeps the time
you hear it at. Refused with the reason, nothing changed: linked clip copies or looping clips
(a tempo curve moves each copy differently — use Make Unique), tracks with a tick
correction, an Automation lane written into a clip or with an LFO timed in
ticks, and Format 2 projects. A Pattern library is rescaled with a PPQN change, as Change PPQN
does it, and Automation Clips' points move with their time. This is not a playback-speed control: the Conductor's tempo map itself changes.

