# Track List and Clips

Every project opens in the **Track List**: each track's clips on a timeline, beside the
track panel (the rows scroll together). {key:SwitchView} or the toolbar's **Track List /
Piano Roll** buttons switch the central area.

{fig:track-list-clips}

## Working with clips

| Action | How |
|---|---|
| Select | Click a clip; Ctrl+click adds or removes; Shift+click selects along the row; drag on empty space for a box; {key:SelectAll} selects every clip; Esc selects nothing |
| Move | Drag a clip: the selected clips move together, also to other tracks' rows (Snap applies) |
| Nudge | {key:NudgeClipsLeft} / {key:NudgeClipsRight}: the selected clips one Snap step earlier / later (one beat with Snap off), never before the song's start |
| Resize / trim | Drag a clip's right edge (its length) or left edge (trims the start; notes stay where they play) |
| Add a clip | Right-click a track's empty timeline → **Add Piano Roll Clip Here**, or {key:AddClip} at the edit cursor |
| Open in the Piano Roll | Double-click, or {key:OpenClip} |
| Duplicate | Alt+drag (linked copies where you drop them), or {key:OpenTool("duplicate")} right after the selection |
| Slice | {key:SliceNotes} slices the selected clips at the edit cursor (two clips showing the same notes) |
| Copy / Paste | {key:Copy} / {key:Paste}: independent copies on the active track at the edit cursor, including from another PlumSpirit window on Windows. {key:Cut} copies before deleting |
| Paste Repeat | {key:PasteRepeat}: the selected clips again a number of times, end to end or evenly spaced |
| Merge | {cmd:MergeClips(Sequence)} or {cmd:MergeClips(Stack)} — a Preview first |
| Delete | {key:Delete} |
| Zoom to the selection | {cmd:ZoomToSelection}: the selected clips across the Track List (in the Piano Roll: the selected notes) |
| Find the playhead | {cmd:JumpToPlayhead}: scrolls to the playhead and resumes a paused Follow Playhead |

While the Track List is shown these keys act on the selected clips, never on the Piano
Roll's notes (Slice cuts clips, not notes); with no clip selected a key says so in the
status bar. Change any of them in Help → Keyboard Shortcuts.

Right-click a clip for its menu: Open in Piano Roll, Copy / Cut, Slice, Duplicate
(Linked / Independent Copy), Paste Repeat…, Nudge Right / Left, Zoom to Selection, Mute /
Unmute, Rename…, Clip Color…, Merge, Delete, and the track's own menu. Every clip edit is
one Undo step.

## Linked and independent clips

A clip marked **∞** shares its notes with other clips: editing one edits all of them. An
independent copy has its own notes. A muted clip is shown faded and hatched; it does not
play, export or count.

## How clips look

A clip shows its notes in miniature — exactly while there are few, as a color-aware picture
when there are millions — never blank. Settings → Notes / Colors → **Display Note Colors** draws
them in their note colors; Settings → Track List → **Clip Body Transparency** sets how see-through the
clip body is.

## Editing a clip

Opening a clip shows its notes in the Piano Roll; the corner says which clip you edit. The
ruler, grid, markers and playhead stay in song time. Every note edit changes that clip's
notes only, and linked copies show it at once.

The Progressor and Selection Analytics also work over the Track List (Selection Analytics
then describes the selected clips). Scroll with the wheel, Shift+wheel for time,
Ctrl+wheel to zoom.

See also [Tracks, Subtracks, Folders and Subchannels](#tracks), [Editing Notes in the
Piano Roll](#piano-roll).

## Patterns and FL-style work

A **pattern** is a set of notes you place many times. Every placed copy (an
*instance*) plays the same notes: change the pattern once and every instance changes.

### Make your first pattern

1. Click **➕ New Pattern** above the Track List or in the Pattern Picker (or
   {cmd:NewPattern}). An empty one-bar pattern appears on the active track at the edit
   cursor, and Paint turns on.
2. Double-click it: the Piano Roll opens it. Draw notes; a new note sounds while you
   hold the mouse button.
3. Click the Track List's empty timeline to place it again (Paint), or drag along a row
   to place one after another. Each stroke is one undo step.

With Paint on and no pattern chosen, a click on the empty timeline makes a new pattern
on that track.

### Pattern Picker and Pattern bar

{cmd:TogglePatternPicker} shows the list at the left of the Track List: each pattern
with a small preview and its number of instances. Click to choose it (and paint it),
double-click to edit it, right-click to rename, color, clone, remove or delete it. The
Pattern bar above the Track List shows the same choice with ◀ ▶ buttons.

* {cmd:ClonePattern} makes a copy with its own notes.
* {cmd:MakePatternUnique} gives the selected instance its own notes (a new pattern).
* Deleting a pattern with instances asks first; Undo brings them back.

### Automation Clips

Automation Clips work like FL Studio's: one point-to-point curve that you place on the
Track List as many times as you like. They are listed in the Pattern Picker under
**Automation Clips**, with a preview of the curve, the parameter and the number of
placements.

* **➕ New Automation Clip** opens its properties: name, parameter (Control Change, 14-bit
  controller or Pitch Bend), MIDI channels, curve type, length and color. **Create** puts it
  on a new track of its own, below the active track, at the edit cursor.
* Click a clip in the list to choose it: with Paint on, a click on a track's empty timeline
  places it there (drag to place several). Double-click opens its properties; right-click
  deletes it with every placement.
* On the Track List each placement shows its curve and points. Drag a point to move it (it
  snaps to the grid; hold Alt for free movement), drag the small circle between two points
  up or down to bend that segment, double-click the curve to add a point and right-click a
  point to remove it. Make the row taller if the points are not shown.
* Every placement shares the curve: an edit changes all of them in one undo step. Right-click
  a placement → **Make Unique** to give it a curve of its own, or **Automation Clip
  Properties…** to change the parameter or channels.
* Placements move, trim, loop, mute and duplicate like other clips. A placement trimmed to
  start inside its curve starts at the curve's value there; the value holds after the last
  point.
* What you see is what plays and what MIDI export writes: controller events on the chosen
  MIDI channels, at each tick where a value changes (Pitch Bend and 14-bit controllers every
  1/96 beat).

{cmd:AutomationClip} is a different tool: it writes a curve, with an optional LFO, straight
into the selected track's events.

### MIDI Out: where new notes go

While a pattern or clip is open, the **MIDI Out** line above the Piano Roll shows the
track, the active subchannel, its **MIDI channel** (choose 1–16; 10 is the General MIDI
drum channel), the **instrument** ({cmd:Instrument}: a Program Change at the song's
start) and the **output**: the Internal SoundFont or an external MIDI device. Changing
the channel is one undo step; notes already drawn keep theirs. PlumSpirit plays MIDI;
FL Studio plugins and samples are not loaded.

### Both views side by side

View → **Track List and Piano Roll Side by Side** shows both at once: one project, one selection, one undo history.
Click a side (or press {key:SwitchView}) to give it the keyboard; it has a thin outline.
Drag the line between them to share the width. Turn it off for the classic single area.

### FL-Compatible keys and mouse

{cmd:ToggleFlProfile} (also in Help → Keyboard Shortcuts → Profile) adds FL Studio-style
keys for commands PlumSpirit has: F5 Track List, F7 Piano Roll, P Draw, E Select,
D Erase, B Paint, F4 New Pattern, F2 Rename Pattern, + / − next / previous pattern,
Ctrl+Shift+C Clone Pattern. In the Piano Roll a **right-click on a note erases it** and
a right-drag erases every note it touches (one undo step); **Ctrl+right-click** opens the
note menu. The PlumSpirit commands those keys had (F2 Note Properties, F5 Repeat Last
Tool, F7 Ghost Outlines) stay in their menus. Keys never act while you type in a field.

### Convert MIDI to Patterns

{cmd:ConvertToPatterns} finds bars whose notes repeat **exactly** and stores each
repeated motif once, placed as linked pattern clips. It reuses identical MIDI — it does
not write or change music: nothing is quantized, transposed or changed, controllers,
tempo and markers stay where they are, and bars a held note crosses stay as notes. A
preview shows the motifs, instances and the size before and after; nothing changes until
**Convert**. After it, every note and event is checked to play exactly as before (a
difference undoes it). Undo restores the notes; {cmd:ExpandPatterns} turns patterns and
linked clips back into plain notes at any time, also after saving.

Bars are the windows (1, 2, 4 or 8 bars): a repeat that starts in the middle of a bar is
not found. Music without exact repeats is left as it is, and the preview says so.

### FL Studio projects

An imported FL Studio project keeps its patterns: each pattern is stored once per
Channel Rack channel and every playlist clip is a linked clip of it, listed in the
Pattern Picker under its FL name. The import checks that the clips play exactly the
notes of the playlist. FL automation clips become Automation Clips placed where they were
in the playlist, on automation tracks (one per FL playlist track that holds them) after the
instrument tracks — channel volume as CC 7, channel pitch as Pitch Bend, an active MIDI Out
control as its CC — and tempo clips become tempo changes when their scale is confirmed;
anything else they drive (Master pitch, other plugins) is listed in the import report.
Audio and plugins are listed there too and not imported. See
[MIDI Import and Export](#midi-import-export).

### Spiderweb projects

**File ▸ Open** also opens a Spiderweb project: a `.spwb` file, or an older project saved as
`.json`. Its shapes become notes as Spiderweb makes them (PlumSpirit's port of Spiderweb's
note engine), on one Track with a Subchannel per Spiderweb channel (MIDI channels 1–9 and
11–16), at the project's PPQ; its tempo line (straight lines as ramps, curves as steps) and
time signatures come along. The import report lists what could not come along: shape
settings newer than the port, formula tempo parts, 31-EDO tuning, and the MIDI file the
project plays under its shapes (open or import that file on its own).
