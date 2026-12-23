# What's New in v1.5.0

* **Editing without fixed limits.** Tools, generators, scaling, duplicating and the
  Spiderweb features work on any number of notes your PC's memory can hold. The last edit
  can always be undone, whatever its size.
* **Copy and paste of any size.** The Windows clipboard carries tens of millions of notes
  over any stretch of music, between projects and PlumSpirit windows.
* **Optional limits.** Settings → Performance / Memory can cap the notes one operation
  reads or makes, and the notes, size and duration of one copy. Each is off until you
  switch it on.
* **Faster large edits.** Tools, applying, undo, redo, delete, copy and paste use several
  processor cores for large selections. The window stays usable while a large edit is
  applied.
* **Trails:** Displacement Acceleration now also changes the time between the trails, so they
  spread out (or bunch up) one after another. When another Feedback or Acceleration has
  nothing to work on, the window says what it needs.

## Highlights from v1.4.2

* **Dense note previews** keep the transformed note colors throughout the Piano
  Roll. Zoom in to inspect individual notes and borders.
* **Rendering limits** are off by default. Enable and edit them under Settings
  → Performance / Memory if you want to cap the number of visible preview notes.
  PlumSpirit marks previews that reach a limit. The full result is applied.

## Highlights from v1.4.1

* **Playback** reduces the work of dense repeated notes. **Minimum velocity** leaves
  quiet notes out of playback. **Keep song time** limits new external onsets in dense
  blocks so releases and channel state can keep moving. Verified Maestro KDMAPI
  versions can send a packet of channel messages due at the same time.
* **Tools ▸ Iterations ▸ Paint V3** brings Spiderweb's Recolor and Liquify
  Colors modes into one window.
* **Piano Roll follow** keeps peak statistics and live keyboard colors
  responsive during and after dense bursts.
* **Custom Shape Drawer** updates the current generator preview in its existing box.
  **Outlines over fill** keeps the outlines' colors visible over Fill or Spam.

## Highlights from v1.4

From v1.4 PlumSpirit is a **community-based Black MIDI editor**: alongside its own tools it
brings in the features the Black MIDI community uses in other programs — Spiderweb's first —
each credited, and tagged **Spiderweb** where it differs from a PlumSpirit feature with the
same purpose (hover the tag; Help ▸ Spiderweb Features in PlumSpirit lists them all). Spiderweb
projects and shape files open directly with {cmd:Open} or by dropping them on the window,
including Spiderweb 1.8.3's funnels (with their gate Range), Glissando runs, shapes turned
after their note pages, tilted Wrapped slices and every kind of gate Range.

PlumSpirit v1.4 also adds two ways to bend time, makes Graph Controls preview as you draw,
gives graphs a set of editing operations, and lets one Math formula line set every note
attribute.

* **Song ▸ Add Key Signature…**: key signatures (seven flats … seven sharps, major or minor),
  replaced or removed with one undo step, kept in the project and the exported MIDI.
* **Note Properties ▸ Change velocity**: every selected note a number of steps louder or quieter,
  stopping at 1 and 127 (Spiderweb's velocity − / + buttons).
* **Chopper ▸ Spiderweb chop rhythm**: Even, Half, Swing, Offbeat, Gallop, Triplets, Accent,
  Stutter or your own pieces repeat along each note from its start (or the song's start), touching
  notes as one, velocities by percent or fixed (Spiderweb 1.8.3's Chop). Spiderweb projects bring
  their Claw, Strum and Chop pages in their order.
* **Gate Shaper ▸ Mould (cut by notes)**: the first group's notes are walls; on each key the
  other notes keep only their parts between two walls (or only the parts outside), trimmed at
  the walls, slivers under a quarter of a note dropped (Spiderweb 1.8.3's Cut with this shape).
* **Gate Shaper ▸ Gate-sensitive merge**: two or more groups of notes (tracks, or Subchannels)
  become one — each key row of the group that moves slides in time until it meets the others'
  notes on that key, gate end to next start; rows with nothing to meet slide by the smallest
  slide or stay (Spiderweb 1.8.3's Gate sensitive merge, to the right or left).
  Up / Down: the group with the lowest (highest) note is cut where the others' notes change
  and each piece slides up (down) until it sits right under (over) them.
* **Gate Shaper ▸ Gate range**: each key's touching notes become back-to-back notes whose gate
  goes from a first to a second gate across the notes — in time (every key cut at the same
  places) or by keys — along a graph, every whole-tick gate an equal share of it, only halving or
  doubling with Steps, the runs' ends fitted or shared out exactly (Exact ends), the whole graph
  over each run by itself if you like (Spiderweb 1.8.3's spam gate Range). Spiderweb projects'
  spam-filled shapes follow their gate Range too.
* **Lines ▸ Wide Pen**: the line becomes a ribbon a number of keys wide — every key the band
  covers gets one note for as long as the band covers it, round as the piano roll looks at the
  beats per key you set (steep parts get wider in time too), round or flat ends, a taper at both
  ends (Spiderweb 1.8.3's Thickness). Spiderweb projects draw their wide-pen lines the same way.
* **Duplicate ▸ Spiderweb copy along a path**: each track's notes copied along a path through up
  to four points (B – E): one copy every so many beats or a number of copies, even or bunched up,
  the copies' corner sliding from point to point, half copies filling the turns, a Subchannel per
  copy (shift, turn or one each), copies going down flipped or a mirror at the peak, which copy
  stays on top, keep inside a key range, stretches bent into curves or arcs, a Speed curve of your
  own, and copies that grow / shrink or turn from the first to the last (Spiderweb 1.8.3's Copy
  along a path). Spiderweb projects make their Copy along a path pages too (all but a formula
  pattern along the path; grown / turned copies are made from the notes, not drawn again).
* **Claw Machine ▸ Spiderweb claw rules**: by time (any period, any slice of any count thrown
  away, the gap closed, stretched back, time bent), or keep and drop every few notes, keys or
  chords, or keep about a share at random — dropped notes can stay shortened instead
  (Spiderweb 1.8.3's claw).
* **Strum ▸ Spiderweb strum rules**: one note of each chord stays and the k-th from it moves
  by a growing (or shrinking) step; notes per step (or a range along the chord), strum ahead,
  ends and velocity in steps, alternate, chop held notes, and cut or wrap at the notes' own
  edges (Spiderweb 1.8.3's strum).
* **Song ▸ Change Visual Time Signature…**: whole bars get a new time signature, each old bar
  one new bar; notes stretch and the tempo scales with them, so nothing sounds different — only
  the bar lines change.
* **Song ▸ Visual BPM Manipulation (Experimental)**: draw a new tempo over the song's time —
  slow, fast, stairs, wild — and the notes stretch and compress on the grid while **what you
  hear stays where it is**. Every note start and end, controller, marker, time signature and
  Master Volume point keeps its time; the report shows the worst error (Apply needs every
  event and every note length within **1 ms**, unless you allow an approximate result), the
  same for a MIDI file export, and suggests a PPQN when the grid is too coarse (**Auto (1 ms)**).
  Presets: current tempo, slow–fast–slow, stairs, wild periodic, local warp, and the tempo
  before the last Visual BPM. **Follow the melody** makes tempo jumps at the melody's notes
  (Burst, Jump, Up–down, Random; skip short notes, back to normal after rests, every n-th note,
  higher notes jump further). One Undo restores the old grid exactly. Linked clip copies,
  looping clips, tick corrections and Automation Clips are refused with the reason (use Make
  Unique first) ([Conductor](#conductor)).
* **Note Editors ▸ Recolor**: shuffle, scatter or cut into clumps the notes' Subchannel colors,
  or stir them — only inside an area (circle, square or diamond, soft or hard edge) if you like
  (Spiderweb's Recolour); keys and times never change.
* **Note Editors ▸ Liquify Colors**: drag a brush over colored notes to push their Subchannel
  colors around (Push, Twirl, Pinch, Bulge, Restore, Smooth, Freeze and Thaw), as Spiderweb's
  Liquify; the drags are kept while the window is open (Restore and Smooth work on them, Freeze
  keeps spots still) until Apply; the notes never move.
* **Tools ▸ Generator ▸ Hz Bass Generator**: spam so fast it sounds like a tone (Spiderweb's
  Hz bass) — the tone's key and cents, tones from selected notes with slides, a parallel tone,
  and 15 synth effects as ramps or LFOs ([Generators](#generators)).
* **Tools ▸ Experimental ▸ Time Manipulator**: a graph reshapes how time runs through the
  selected notes (as positions, or as a speed), with 21 time functions — warps, speed,
  density equalization, swing, acceleration, elastic anchors, beat- and bar-locked warps,
  gate-, chord-, velocity-, pitch- and lane-based timing, index curves, reference alignment,
  envelope dilation, interval redistribution, mirrored and permuted segments, periodic phase
  modulation and two-stage composition — plus the shared Subchannel / Pitch Offset Drivers,
  Remove Overlaps and Graph Controls. Unlike Visual BPM, the music's audible timing changes.
* **Graph Controls preview live**: while a Graph window is open, the Piano Roll preview follows
  every drag, formula, preset and range change **before OK**. OK keeps it; Cancel returns the
  preview to the settings. Apply waits until the graph is confirmed ([Graphs](#graphs)).
* **Graph operations**: the Graph window's **Operations** section has 21 edits — normalize,
  scale, offset, stretch, mirror, invert, repeat, ping-pong, rotate, snap, quantize, smooth,
  sharpen, simplify, resample, interpolation, mix with a copied graph, envelope, seeded noise,
  a formula of x and y, and region-only shaping. Each is one step of the window's Undo.
* **Math Functions — Generator ▸ Attributes (one line)**: one line such as
  `x = t; y = 0.5 + 0.45*sin(2*pi*a*t); vel = 64 + 50*sin(2*pi*t); gate = 0.5; sub = floor(4*t)`
  sets the curve and each note's velocity, gate and Subchannel ([Note Generators](#generators)).
* **Spiderweb Notes on the Windows clipboard**: notes copied in Spiderweb paste into the Piano
  Roll with Ctrl+V when the clipboard holds no PlumSpirit music, and notes copied in PlumSpirit
  are offered as Spiderweb Notes as well (up to 1,000,000 notes on the 128 standard keys), so
  they paste in Spiderweb too. Timing is converted between the two PPQNs; one track per channel.
  A **Spiderweb share code** (shapes copied with Copy share code, as text) pastes with Ctrl+V
  as the notes those shapes make, at the cursor, each channel slot on its own channel.
* **Glissando Run** (Lines generator, c31): the line becomes a glissando — short notes on the
  picked keys only (white keys, pentatonic, triads … from any root), in the order the line
  crosses them, one per step (the grid nearest one key per step, or a fixed note value) or
  where the line crosses each key; copies a picked key above or below.
* **Nested Fill** (Custom Shape generator, c26): the inside filled with copies of the shape,
  each smaller one inside the one before (shrinking toward a center point you place, turning
  if you like), each step on a Subchannel of its own; skip every other step for rings. The
  **Even band** way shrinks the inside inward instead, every step equally thick all round.
* **Lines ▸ Bridges / Morph Between Lines** (Spiderweb's Add Between for open lines): up to
  500 in-between lines, their spacing, each on a Subchannel in turn, and the next line paired
  end to start.
  A push per line bends the in-between lines (they leave or reach that line that way), a line
  between the first and the last works as a key (Smooth goes through it without a corner), and
  per-line velocities step across them.
* **Shape A→B Morph** (Custom Shape): up to 64 in-between shapes, their spacing (crowded toward
  either end), and each on a Subchannel in turn (Spiderweb's Add Between).
* **Ripples** (Custom Shape generator, c27): rings grow out from the shapes drawn inside the
  outline (or from its center) to the outline, each ring on a Subchannel of its own; reach the
  outline on its own or set the biggest ring, spacing, turn, skip, and fill or empty the inner
  shapes.
* **Spiderweb Shape Engine** (Custom Shape generator, c33): the shape — main contour, extra
  contours and holes, or a library shape — becomes notes exactly as Spiderweb makes a custom
  shape: outline, filled, spam or outline spam, with Spiderweb's spam gate, ends and start — and
  **Tiles inside**: another drawing (circle, square, diamond, triangle) repeated like wallpaper
  and cut at the outline, in grid or brick rows, every other one flipped if you like, each tile
  on a Subchannel by diagonals, columns, rows or a checkerboard.
* **Spiderweb projects**: shapes with a Tiles inside fill now open with their tiles; a Nested or
  Ripples inside fill is named in the import report and made as a plain fill.
* **Spiderweb projects open**: File ▸ Open reads `.spwb` and older `.json` Spiderweb projects —
  the shapes made into notes, the tempo line and time signatures, with an import report.
* **Domino, both ways**: a note copy also puts Domino's own clipboard data on the Windows
  clipboard (one Domino track per channel), so Ctrl+V in Domino pastes it; notes copied in
  Domino paste into the Piano Roll (each Domino track on its own channel). **File ▸ Export Domino
  Song (.dms)…** writes the project as Domino's song file — tempos (exact to the microsecond in
  Domino), time and key signatures on the Conductor track, one track per track and channel.
* **Custom Shape Drawer** (Tools ▸ Generator, or **Drawer…** in the Custom Shape generator):
  draw shapes with Line, Polyline, Freehand, Curve, Arc, Square and Circle, cut them with Slice
  and Lasso, mirror, deform and trace over a picture; keep them in a shape library (with folders)
  and use them on the piano roll through the Custom Shape generator ([Note Generators](#generators)).
* **Gate Shaper** (Tools ▸ Note Editors, and the note menu's Advanced Transform): Spiderweb's
  gate edits on any notes, key row by key row — Fill gaps, Gate-aware flip, Run trim, Wrapped
  slices (each slice on its own Subchannel), Sustain, Gate extend, Gate subtract and Channel per
  strip.
* **More graphs at once**: one tool run combines up to **64** switched-on graphs (was 16). Up
  to 16 the result is exactly as before; above, each graph gets fewer levels (32 graphs: 16
  levels, 64 graphs: 4), as the Graph window reports.
* **Graphs that now work**: graphs on the shared **Pitch / Subchannel Offset Drivers** (their
  switch gives on/off spans; their settings vary per note) and on every **Group Notes**
  setting that was read once — per group (scale, mirror, transpose steps, clones, fit, split,
  thinning, mapping, permutation, stagger, fill, shape copy, degrees, scale series) and per
  note (the action, the split rest, the auto-group criterion). The same for the
  **Randomizer** (per slot, note, bar, cell or region), the **Riff Machine** (per run of bars)
  and **Chord Progression** (per chord): no setting is read once for the whole result any
  more. The few that make the structure all units share (an order menu, the region kind,
  the riff's length and copies, the chord count and length) say why they take no graph.
* **Fixes**: Scramble, Advanced Move and the Funnel Generator no longer overflow on notes at the
  very end of the tick range.

# What's New in v1.3

PlumSpirit v1.3 makes Graph Controls and Text MIDI Art work the way they should, completes
the track menus and makes big files load with more of your CPU.

* **Patterns — Generator / Manipulator** was removed from the Piano Roll tools (the owner
  retired it). A preset saved for it says so and is not applied; no other tool runs in its
  place. **Playlist Patterns are unchanged**: making a Pattern from clips, painting and
  multiplying its instances, Make Pattern Unique, Convert MIDI to Patterns and FL Studio
  Pattern import all work as before.
* **Graph Controls**: hold the left mouse button on any point and drag it — the first and last
  points too, in both directions (before the first and after the last point the graph keeps
  that point's value). Graphs on many per-note settings that used to do nothing now change
  the notes; settings no graph can drive have no graph button ([Graphs](#graphs)).
* **Text MIDI Art** has a **Font** setting: PlumSpirit Line (the built-in font, still the
  default) or any installed font family, chosen from a searchable list with a live preview of
  the highlighted font drawn as the notes will be. Installed fonts are drawn as filled
  letters with their own spacing and kerning. A preset whose font is not installed here is
  drawn with PlumSpirit Line, and PlumSpirit says so.
* **Track List**: right-click the empty part of a track's or a subtrack's lane for **Add Track
  Below**, **Add Tracks Below…** and **Delete Track** (they were only under Track ▸).
* **Big files**: loading, exporting and checking a MIDI file use every CPU thread but one (up
  to 32; v1.2 stopped at 8). While a loaded file is opened in the editor, the progress bar says
  "opening it in the editor" instead of staying at "checking the project…"
  ([Performance and Diagnostics](#performance)).

# What's New in v1.2

PlumSpirit v1.2 adds new tools, more functions for existing ones and a new way to drive
settings with drawn graphs. Every new tool works like the others: a tool window with Preview,
Apply as one Undo step, Cancel, Reset and presets ([Note Tools](#tools)).

## Graph Controls

**Graph Controls** replace Control Sweep: the small graph button next to a number, menu or
switch opens a curve editor ([Graphs](#graphs)). Draw points, use the templates, make the curve
**Stepped**, **Copy** / **Paste** it to another setting, or save it as a named **Preset**. Inside
the plot, Tab and Shift+Tab select a point, the arrow keys move it (Shift moves ten times as
far) and Delete removes it. **Along** chooses what the curve runs along — the selection's time,
pitch, note order, velocity, Subchannel or each bar — and the plot names its left and right
ends. Old Control Sweeps open as switched-off or identical graphs.

## New tools

* **Math Functions — Generator** and **Math Functions — Experimental** share one expression
  language (comparisons, `if`, `piecewise`, `lerp`, seeded `rand`, `deriv`, `integral` …).
  The Experimental tool changes the selected notes by formulas, simultaneously or in order.
* **Text MIDI Art** (Generators) draws typed text with PlumSpirit's own single-stroke font:
  filled, outlined or as strokes, bent along paths or circles, layered, tiled.
* **Funnel Generator** (Generators) — Spiderweb's funnels in the generation box.
* **3D Box / Shape** (Generators) — boxes, pyramids, prisms, octahedra, spheres or your own
  outline, rotated and seen through a camera, with hidden parts removed.
* **Tumours V2 — Line / Curve Growth** (Iterations) grows Spiderweb's tumours along the
  selected line.
* **Scramble** (Experimental): permutations of notes and groups.
* **Advanced Move** and **Capture Slices** (Piano Roll): moves by formulas, references and
  grids; cutting the selection at the note boundaries of the track below or above.

## More functions

Slice (15 functions), Note Outline (21), Claw (any number of stages), Paint Color (a color
per time index), Multi-Lines and more. **Clip Properties** gains **Mass Change** (Domino-style
V / S / G / N / T changes with Preview) and **Advanced Operations**: 21 operations on the selected
clips — placement, loops, names, colors, transposition, expressions, Subchannel and channel maps,
a note filter and a note-index graph — in the order you choose, as one Undo step.

## Look and timing

**FL Studio Dark** joins the themes (Settings → Appearance). The scroll wheel over the ruler,
the Conductor lane and the Pattern bar zooms time; pressing there seeks like the ruler. FL
Studio projects keep their own tempo base (the PPQ in the file's header). **Reinterpret** in
File → Project Properties → Change PPQN keeps every tick and tempo and changes only the PPQN,
so a song whose file stated the wrong time base plays at the right speed.
