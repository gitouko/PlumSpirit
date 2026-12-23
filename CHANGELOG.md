# PlumSpirit changelog

## v1.5.0

Editing

- Tools, generators, scaling, duplicating, Image to MIDI, score files and the Spiderweb
  features have no fixed note ceiling. What fits in memory works. An operation that does
  not fit stops before the project changes and says so.
- Context, other-track and captured notes are read whole. Before, very large projects
  could give a tool only the first 1,048,576 or 20,000,000 of them without saying so.
- Repeats, slices and particle emissions run to the end of a long note instead of stopping
  after a fixed count.
- The newest edit can always be undone, whatever its size. The undo budget applies to older
  steps.
- Large edits are applied on a worker with progress and Cancel; the window stays usable.
- Tools, applying, undo, redo, delete, copy and paste use several processor cores for large
  selections. The notes they make are the same for any number of cores.
- Generators draw their shapes once instead of twice when the cheap size bound is small
  enough. Lines with a wide pen and Hz Bass are several times faster; Funnel and Custom
  Shape are also faster.
- A script that removes a million notes or more asks first. Before, it was refused.

Clipboard

- No fixed limit for notes, size or duration. Copies within the sizes of v1.4.2 keep its
  format; larger ones use version 3 of the payload (docs/MUSICAL_CLIPBOARD.md).
- A copy is compressed only when it would fill a large part of the free memory. Compressing
  took longer than everything else a copy does.
- Cut removes the notes only after Windows has taken the copy. A failed copy names the
  reason.

Settings

- Settings → Performance / Memory has optional limits for the notes one operation reads or
  makes, and for the notes, size and duration of one copy. All are off by default.

Fixes

- Trails: Displacement Acceleration also changes the spacing between the trails (Trail
  Separation), on both sides of the source. Without acceleration the spacing stays even.
  The window says when another Feedback or Acceleration cannot change anything.
- Taking a selection into Spiderweb keeps every note (it kept the first 2,000,000).
- The threads that draw dense notes always end when their view closes. One could miss the call
  and leave PlumSpirit waiting.

Development

- One packaging tool (tools/package.py), one editing benchmark (edit_bench, compared by
  tools/bench.py) and one guide (AGENTS.md) replace the version-specific scripts and
  examples. docs/LIMITS.md lists every limit that remains and why.
- The mingw-w64 build gives back the memory of threads that have ended. MSVC builds always did.
- The source is about a fifth shorter: one compact layout, one implementation of tools that
  had two, shared code for generators and tests, no unused functions. No feature was removed.
- No dependency was added, removed or upgraded. Lua API stays 0.2.0.

## v1.4.2

- Dense Piano Roll previews keep transformed subchannel colors, velocity shading
  and note borders throughout the visible result. The same renderer covers tool,
  batch, import and drag previews.
- Note rendering is unlimited by default. Settings → Performance / Memory
  offers optional, editable tool and batch/import preview limits. A notice
  appears when a preview reaches its configured limit.
- Dense previews build in the background and are refreshed when the view,
  operation or note appearance changes.

## v1.4.1

- Playback reuses controller and reset merge positions across note events. Timed
  outputs reuse the timestamp for events at the same tick. The scheduler reads
  consecutive filtered starts directly from the note store on uncorrected external tracks.
- Audio Settings adds a playback-only minimum velocity, separate filter counts, and
  scheduler and consumed-frame diagnostics.
- Keep song time bounds external onset admission in each audio block. Releases
  and channel state can continue when a dense stream exceeds the output budget.
  A route stopped by its delivery safety limit stays separate from the internal synth.
  Raw note filtering preserves the release sequence of repeated notes.
- The verified Maestro 0.2.4 KDMAPI driver uses same-time channel packets. Audio
  diagnostics distinguish channel packets, short sends, skipped onsets, and uncertain
  delivery. Other WinMM and KDMAPI devices use ordered short sends.
- Panning dense Piano Roll views reuses exact velocity summaries in the Event
  Graph. The graph retains its average, peak, selection, and editing behavior.
- Paint V3 brings Spiderweb's Recolor and Liquify Colors into one Iterations window.
  Each mode uses its existing presets, settings, and note operation.
- The Progressor uses exact indexed peak queries during dense playback and
  retains the reached peaks through the tail. The Piano Roll shows exact
  live key counts on large scores without rebuilding a heap for each frame.
- Custom Shape Drawer replaces the active generator preview in its current box.
  The Spiderweb Shape Engine can put colored outlines over Fill or Spam.

## v1.4 (1.4.0)

- **PlumSpirit is now a community-based Black MIDI editor** (owner direction 2026-12-02,
  D14-011): README, About, Help (Introduction, What's New, new page "Spiderweb Features in
  PlumSpirit"), the Windows file description and manifest say so. Spiderweb-derived features
  with a PlumSpirit twin carry a **Spiderweb** tag in the tool window with the difference on
  hover (`transform::spiderweb_labels`, 20 labels, test-checked against the tools).
- Spiderweb projects: funnels saved by Spiderweb 1.8.3 (a "gate" and a gate Range in place of
  gate0 / gate1) use 1.8.3's grid (`funnel_grid`: whole-tick gates, the Range by the way to the
  wall or by how far the funnel has opened, Steps) and axis (`axis_ref`: where the line meets
  the wall); Hz bass funnels are reported (made without their Hz repeats).
- Opening Spiderweb files directly: Spiderweb shape files (`.json`, name + strokes) open in the
  Custom Shape Drawer (`shape_draw::from_spiderweb_shape`); projects, MIDI files, FL Studio /
  Domino / Spiderweb projects, shape files and archives dropped on the window open as with
  File → Open; the Open dialog lists `*.spwb; *.json` as Spiderweb files.

- Spiderweb projects: flips after note pages (`engine.before_step` / `unflipped` with
  `fx.flip_shape`: the pages run on the drawing flipped back, their result flipped within its
  box).
- Spiderweb projects: velocity lines drawn after a note page (`fx` "vel" steps, Spiderweb 1.8.3
  `fx.velocities` over `engine.line_span`) set the notes' velocities where they start.
- Visual BPM Follow the melody: **Strength** (parity S06; Spiderweb 1.8.3 `melody.graph_at`
  with `tempo.bent`): Grow / Fade / Swell / Dip from the first jump to the last, on top of the
  pitch shares, both ways (Keep the audio, catch-up).
- Gate Shaper: **n12 Mould (cut by notes)** (parity S31; Spiderweb 1.8.3 `mould.py`
  `mould_rows` / `mould_cut`): walls = the first group (track / Subchannel), inside / outside,
  parts under 25 % of their note dropped; every gap between walls counts as inside (notes have
  no outline to ask).
- Gate Shaper: **n11 Gate-sensitive merge** (parity S30; Spiderweb 1.8.3 `merge.py` `_merge`
  with shapes kept apart): groups by track or Subchannel, to the right / left, leftover rows
  slide by the smallest slide or stay; a group wholly behind a row is left out.
- Gate Shaper: **n10 Gate range** (parity S07; `spiderweb::gaterange`, Spiderweb 1.8.3
  `gaterange.py`): steps_of / y_gate / halved / range_squares / RangeKeys; time, keys up, keys
  down; Steps; Fit. Spiderweb projects: custom shapes' spam gate Range (time / keys; "each key
  row by itself" and Exact ends reported).
- Lines: **c32 Wide Pen** (parity S01; `spiderweb::pen`, Spiderweb 1.8.3 `pen.py`): band
  notes (round via `shrink::near_rows`; flat ends / taper via the convex hull of each piece's
  circles), Thickness 1 – 128 keys, round at k beats per key. Spiderweb projects make wide-pen
  lines (Thickness, pk, pen ends / taper / width from speed with ink).
- Duplicate: **n13 Spiderweb copy along a path** (parity S23; `spiderweb::copypath`, Spiderweb
  1.8.3 `copypath.py`): straight stretches through B – E, One copy every / Number of copies,
  Speed even / up / down (restart per point), Copies on the points, half copies at the turns,
  Colours Keep / Shift / Turn / One each as Subchannels, Flip each / Mirror, On top, Keep inside.
  Spiderweb projects run their Copy along a path pages (bent stretches, patterns, custom Speed,
  grown / turned copies reported); flips, turns and velocity lines before any page are dropped
  as Spiderweb drops them.

- Spiderweb projects: upright Wrapped slices pages (`spiderweb::after::apply_wrap`, Spiderweb
  1.8.3 `wrap.py`): rows cut into Round / Even slices, colours in turn; tilted ones reported.
- Spiderweb projects: Trim shape pages (`spiderweb::after::apply_trim`, Spiderweb 1.8.3
  `trim.py`) run in their place among the note pages; switched-off pages do nothing.
- Song: **Add Key Signature…** (parity S40, Spiderweb's Conductor key signatures):
  `editor::controllers::{key_signatures, prepare_key_signature, key_name}` on meta 0x59 events,
  one undo step, kept by .lup and MIDI export.
- Note Properties: **Change velocity** by −126 … +126 steps, stopping at 1 and 127 (parity S17,
  Spiderweb's velocity − / + buttons).
- Chopper: **n12 Spiderweb chop rhythm** (parity S20): Spiderweb 1.8.3's `chop.py` — 8 built-in
  rhythms or drawn pieces, step length or one-tick steps, from the song's start, touching notes
  as one run, velocity amount, fixed velocities; its preflight counts the pieces. Spiderweb
  projects: the 1.8.3 note pages (`fx`) run in order (Claw, Strum, Chop); other pages are
  reported (parity S42).
- Claw Machine: **n12 Spiderweb claw rules** (parity S21): Spiderweb 1.8.3's `claw.py` — time
  mode (typed periods, any k/n slice, stretch, bend, short notes, stacked notes keep the
  longest), every few notes / keys / chords, random, shorten; the engine port takes typed
  periods and slices too.
- Strum: **n12 Spiderweb strum rules** (parity S19): Spiderweb 1.8.3's `strum.py` — geometric
  steps by tension, ahead, end and velocity steps, alternate, chop, notes per step and keys
  ranges, Cut / Wrap edges, the 4,000-beat cap; the Spiderweb engine port (`spiderweb::after`)
  is on the 1.8.3 rules too (projects and share codes).
- Visual BPM: curve-written Automation lanes move with their events (each point keeps its
  heard time) instead of refusing the plan; content lanes and tick-rate LFOs are still refused.
- File ▸ Open: **Spiderweb projects** (`.spwb` gzip JSON and older `.json`; `interop::spwb`,
  `codec::gzip_decompress`): shapes through the ported note engine, tempo line, time
  signatures, import report; a `.spwb` is never taken for a `.gz` archive.
- Lines c30 Morph Between Lines (Spiderweb's Add Between for open lines): up to 500 in-between
  lines (MAX_BETWEEN), .spacing, .colors (Subchannels in turn), .reverse (end-to-start pairing).
- Follow the melody, the catch-up way: catch-up shapes Ease / Rise / Ramp (upstream
  `catch_weight`, push solved so each jump lands on time).
- Visual BPM with a PPQN change rescales the Pattern library, and Automation Clips' points move
  with their song time (both were refused).
- **Song → Change Visual Time Signature…** (Spiderweb's rebar; `editor::rebar::plan_rebar` on
  Visual BPM): per-bar factors, the old signature and tempo back after the bars, ramps across a
  factor change refused.
- Visual BPM: **Follow the melody** (Spiderweb's Melody, Keep the audio way;
  `editor::melody_tempo`): runs, top notes, every step, Burst / Jump / Up–down / Random,
  higher notes jump further.
- **Song → Visual BPM Manipulation (Experimental)**: draw a new tempo curve over the song's
  seconds; every note start and end, event, track end, time signature, marker, Master Volume
  point, loop range and view moves through one elapsed-time map (`model::retime`, nearest
  whole tick from the exact inverse, from absolute time — no drift). The report gives the
  worst event and note-length error, p50/p95/p99, collapsed notes, and the error of the
  tempo events a MIDI export writes. Apply needs ≤ 1 ms (or an explicit approximate result);
  one Undo restores the grid exactly. Refused with the reason: linked copies, looping clips,
  tick corrections, Automation definitions/Clips, Format 2, Pattern library + PPQN change.
- **Tools → Experimental → Time Manipulator** (`time_manipulator`): graph over normalized
  time as positions or speed, length and duration policies, 21 functions (n01–n21) and the
  shared Subchannel / Pitch Offset Drivers, Remove Overlaps and Graph Controls (25 entries).
- **Graph Controls**: the Graph window's draft drives the live preview before OK (Cancel
  restores, Apply waits for OK; a result computed from an unconfirmed graph is never
  applied); superseded preview jobs no longer block the window. 21 **graph operations** with
  the window's own Undo.
- **Math Functions — Generator → Attributes (one line)**: `x`, `y`, `vel`, `gate`, `sub` in one
  line of named formulas for strokes, notes and filled rows; empty = v1.3 output.
- Lines: **Glissando Run** (c31; Spiderweb's Glissando tool): picked keys, auto / fixed step,
  grid or on-the-line timing, note length, copies above / below.
- Custom Shape: **Nested Fill** (c26; Spiderweb's Nested fill, Scaling): steps, last size,
  spacing, turn, Subchannels in turn, skip, center point; each mirrored instance nests alone.
  Way **Even band** (nested.py "band"): the inside eroded step by step (exact capsule erosion,
  `GeomSpec::inset`), each step's band up to the next depth.
- Visual BPM Follow the melody: **the catch-up way** (`melody_tempo::catch_up_points`): the
  jumps and their catch-ups written into the Conductor, every jump on time, notes keep their
  ticks.
- Fixes: Liquify Colors takes colors from each note's own track; the ported Hz engine no
  longer panics on an empty run (pitch effect far out); the Hz Bass box must end before 2^52
  ticks.
- **Recolor** (`recolor`, parity S24): Spiderweb's Recolour — Shuffle, Scatter (torn), Stir (turn,
  twist, center, Escape / Wrap edges, squeeze, Bulge lens, Kaleidoscope, Ripple sideways / up /
  rings, Wring, Straight to round; `stir_from`, `bulged`, `bent`), Clumps
  (bands / swirl / wedges, angle, center, push, tightness, rough edges by smooth noise); Colors,
  Shares, Amount, steady seeded dice per note / chord / run; same-key overlaps never share a
  new color.
- **Liquify Colors** (`liquify_colors`, parity S25): Spiderweb's Recolour Liquify as a
  pointer tool — a bend map over the notes' box, Push / Twirl / Pinch / Bulge dabs, colors
  fetched from the notes' own Subchannels; notes never move.
- Ctrl+V pastes a **Spiderweb share code** (copied shapes) as the notes the ported engine makes
  of them (`interop::spwb::share_to_clipboard`, parity S43).
- Fix: Spiderweb Notes, Domino and share-code pastes give every note its channel's Subchannel
  (`Clipboard::from_channel_records`); they were refused with "A copied note refers to a
  missing Subchannel".
- **Hz Bass Generator** (`gen.hz_bass`, parity S35 / S36): the ported Spiderweb Hz bass
  engine with a native front end — tone key / cents / BPM, whole-tick and Auto gates, tones
  from selected notes, slides, parallel tone, 15 effects (ramp or repeating), effect strength.
- Custom Shape: Shape A→B Morph (Spiderweb's Add Between): up to 64 shapes drawn, their
  spacing, and each shape on a Subchannel in turn.
- Custom Shape: **Ripples** (c27; Spiderweb's Ripples): rings from the inner shapes (or the
  center) to the outline; rings, reach the outline / biggest ring, spacing, turn, Subchannels,
  skip, plain or empty inside.
- **Domino**: copy / paste in Domino's own clipboard format (`MidiPortalSequence`, layout from
  Spiderweb 1.8.3, gates over 65,535 cut on copy) and File ▸ Export Domino Song (.dms)… (the
  MIDI export's events as Domino items; round trip through the v1.1 Domino importer tested).
- **Spiderweb Notes** (format v1, protocol name kept): bounded reader/writer in the engine;
  Ctrl+V pastes Spiderweb Notes from the Windows clipboard when no PlumSpirit music is there,
  and a note copy also puts Spiderweb Notes on the clipboard (≤ 1,000,000 notes, keys 0–127,
  one track per channel).
- Fixed: Scramble, Advanced Move and the Funnel Generator overflowed (debug) or wrapped
  (release) on notes at the far end of the tick range; they saturate now.
- Every Time Manipulator control has help text.
- Custom Shape Drawer (Tools ▸ Generator ▸ Custom Shape Drawer…): its own board, eleven tools,
  snapping, mirror, layers, deform, tracing picture, shape library (save / open / rename /
  delete, share and import); "Use on the piano roll" opens the Custom Shape generator with the
  shape. The generator's library takes open strokes (`~`) and shapes up to 16,384 points.
- Gate Shaper (Note Editors): Fill gaps, Gate-aware flip, Run trim, Wrapped slices, Sustain,
  Gate extend, Gate subtract, Channel per strip, Fold Subchannels — Spiderweb 1.8.3's gate,
  strip and fold edits on any notes.
- Graph Controls: graphs on the shared Pitch / Subchannel Offset Drivers apply (v1.3 ignored
  them on every tool); all 22 Group Notes settings v1.3 read once act per group or per note,
  and ten more Group Notes settings that accepted a graph but ignored it; the Randomizer's 44,
  the Riff Machine's 48 and Chord Progression's 53 read-once settings act per slot / bar /
  chord (11 structure settings say why they take no graph) — graph::READ_ONCE is empty. Runtime audit:
  `examples/v14_graph_effects.rs` → docs/v1_4/evidence/GRAPH_EFFECTS.tsv.
- Graph Controls: one run combines up to 64 switched-on graphs (was 16; 128-bit group key;
  identical results up to 16 graphs).
- Version 1.4.0 (release label v1.4). Lua API stays 0.2.0.

## v1.3 (1.3.0)

### Local complete-delivery update

- Keep the release display name **PlumSpirit v1.3** and Windows/workspace version 1.3.0.
- Include the complete portable distribution: all original examples, documentation,
  notices, current MSVC runtime DLLs and the GeneralUser GS SoundFont. The full source
  also contains the reference documents and restored historical documentation.
- Add the native progress-reset binding `plum.clear_progress`.

### Original v1.3 changes

- **Removed: Patterns — Generator / Manipulator** (Tools → Experimental), retired by the owner. Its presets are refused with a notice ("…was removed in PlumSpirit 1.3 … no other tool is run instead"); nothing else runs in its place. Playlist Patterns (Pattern bar, linked instances, Make Pattern Unique, Convert MIDI to Patterns, FL Studio Pattern import, the Lua example *MIDI Pattern Laboratory*) are a separate feature and are unchanged.

- **Graph Controls:** every point of a graph — the first and last too — moves when you hold the left mouse button on it and drag (no Shift needed; a quick drag no longer misses the point); before the first and after the last point the graph keeps that point's value. Graphs on many per-note settings that used to be ignored now change the notes (1,243 settings fixed); settings a tool reads once per run (some generator and Group Notes settings) no longer offer a Graph button, and a graph an older preset stored on one shows **Remove graph**. `docs/v1_3/GRAPH_EFFECTS.toml` lists every setting and its result.
- **Text MIDI Art → Font:** PlumSpirit Line (the built-in font, still the default) or any installed font family, chosen from a searchable list with a live preview of the highlighted font drawn as the notes will be (on a worker, never blocking the window). Installed fonts are drawn as filled letters with their own spacing and kerning. A preset whose font is not installed on this computer is drawn with PlumSpirit Line and the status line says so. Presets made before give exactly the same notes.
- **Track List:** right-clicking a track's or a subtrack's lane now offers **Add Track Below**, **Add Tracks Below…** and **Delete Track** directly (as the Conductor lane offers Add Track), not only inside the Track submenu.
- **Loading a MIDI file:** once the file is read, the progress bar says "opening it in the editor" while the editor builds its views, instead of staying at "checking the project…"; the log records how long that took.
- Corrupt `.lup`, FL Studio and Domino files are covered by new mutation tests (no crash on truncated or damaged files).

## v1.2 (1.2.0)

- **Graph Controls**: a **Graph** button next to every setting that can follow a graph (in the base settings and inside Advanced functions) opens that setting's own graph window — "Graph: Tool › Function › Setting" — to draw its value along time, pitch, note order, velocity, subchannel or the bar (the window names both ends of the one you choose): draggable points (Shift = free), click to add, right-click to delete, exact numbers for the selected point, Flat (off) / Rise / Fall / Hill / Valley, the range shown (From / To), "% of the value" / Add / Replace, a formula in `x` (e.g. `50+50*sin(x*2*pi)`, with the sampling error shown), its own Undo / Redo, OK / Cancel. A new graph starts flat at the box's value, so nothing changes until you draw. Graphs are saved in tool presets.
- Old Control Sweep settings keep working exactly as before; Advanced → Control Sweep shows which settings follow a graph and **Convert to setting graphs** moves an earlier preset's sweeps into the settings' own graphs with identical results. The old ten-target section is folded away as "Old Control Sweep (earlier presets)".
- **Claw Machine**: the Multi-Stage Distortion Curve takes any number of stages (up to 16,384) instead of four; one to four stages give exactly the same result as before. The stage editor gains Insert, Duplicate, move ◀ ▶, Count, Copy and Paste, and draws thousands of stages as one band.
- **Slice** is a Piano Roll tool again with fifteen new functions (Advanced): Onset threshold, Reference-track onsets, Groove-offset grid, Real-time interval (follows tempo changes), Rhythm pattern, Density-adaptive, Gate-proportional, Per-note expression, Chord-synchronized, Mirrored, Velocity envelope, Gate redistribution, Boundary-list cycling, Region segmentation and Hybrid precedence. Slice's first ten functions give exactly the same notes as before.
- **Paint Color → Time-index Subchannel pattern**: colors notes by their order in time (per note, per chord or per onset) with a start, stride, pattern and offset; past the end of the pattern it wraps, holds the last entry or creates new Subchannels. The pitch modes are unchanged.
- **Line generator → Multi-Lines**: any number of lines (up to 256) drawn at once, each on its own Subchannel offset, plus phase offset, repetition, a gate / velocity envelope along the lines and bridges / morphs between neighbouring lines. Presets made before give the same notes.
- Every eligible tool now lists **Graph Controls** as one of its shared four functions.
- **FL Studio projects with a modified PPQ** (the "PPQ mod" saved in the project header — 1,920, 2,048, 4,096 or 65,535): the import report now names the time base ("2,048 PPQ, from a modified project header"); notes, clips and tempo are read in it, as FL Studio places them.
- Fixed: FL Studio's time signature imported as 4/8 when the project said "4 beats per bar, 8 steps per beat" — FL's second number is the step grid, not the beat unit. Such projects now open in 4/4 and their bar numbers match FL Studio's (DTYD, the GM Blacking Pack templates).
- **File → Project Properties → Change PPQN → Reinterpret** keeps every tick and tempo and changes only the PPQN, so a song whose file stated the wrong time base plays at the right speed (Undo restores it).
- When playback cannot keep up and the song stretches, the status bar now says so: "Playback is running at about N% of real-time speed", with the reason (rendering or the MIDI output) and what helps.
- **Dark themes for FL Studio users:** Settings → Appearance → Theme now offers **FL Studio Dark** (slate panels and Piano Roll, orange highlights, a green playhead) beside PlumSpirit's Dark, Light and System.
- **The area above the grid works like FL Studio's timeline:** the mouse wheel over the ruler, the Conductor lane under it and the empty part of the Pattern bar zooms the Track List in and out around the pointer (also over the Piano Roll's ruler); clicking or dragging anywhere there sets the position or selects time — the Conductor lane is no longer a dead gap. The Pattern bar has its own background (it showed black in the light theme).
- **Clip Properties → Mass Change (Domino style):** V (velocity), S (step), G (gate), N (note number) and T (tick) for every note the clips play, each written as n, n%, *n, /n, +n, -n or =formula; Preview shows what each field becomes; Apply makes one undo step with Transpose and Velocity.
- **Formulas everywhere understand more:** comparisons (< <= > >= == !=), if(), piecewise(), and(), or(), not(), lerp(), smoothstep(), step(), whole-number gcd() / lcm() / idiv() (exact up to 2^53), seeded rand() / randint(), and deriv() / integral() over the first variable. Every earlier formula gives the same value.
- **Math Functions — Generator** (Tools → Generators): notes from formulas — a waveform to start from and 21 functions (parametric and polar plots, implicit contours, inequality regions, recurrences, modular lattices, piecewise curves, harmonic sums, FM, Mandelbrot / Julia fields, cellular automata, attractors, a seeded density sampler, derivative / integral trajectories, streamlines, ribbons, tiling, a map of the selected notes and a multi-output map for start, key, gate, velocity and Subchannel), with the shared Subchannel / Pitch Offset Drivers, Remove Overlaps and Graph Controls.
- **Scramble** (Tools → Experimental): cuts the selection's time into equal slices and puts them back in another seeded order — every note keeps its place inside its slice. 21 functions: derangement, within-bar shuffles, alternating-bar reversal, rotation, per-key / per-Subchannel / synchronized-track orders, chord and onset exchanges, velocity and density orders, block exchange and reverse-mirror, weighted and Markov chains, a rhythm motif pool, a rising strength, pairwise swaps, gate repair, a controller lane that records each slice's origin, and fixed first and last slices.
- **Advanced Move** (Tools → Piano Roll): moves the selected notes by exact ticks and semitones, with 21 functions that shift each note by grid steps, the selection's own length, a curve, its key, velocity, Subchannel or order, alternating groups, a parametric path, a rotation, seeded jitter, a mirror, a wave, a bar phase or a formula — and that keep moved notes on the grid, inside their span, near the reference track's onsets, apart on a key, clear of unselected notes, or louder / longer the farther they moved.
- **Note Outline** gains 21 functions: inner / outer / both bands, thickness that changes over time, by key or tapers at the ends, cell patterns of dashes, rounded corners, stepped (chamfered) outlines, several rings, a velocity fade with the distance from the art, exact inheritance from the nearest note (its velocity, its length), Subchannels by ring, row, order or side, thinning and thickening, seeded edge noise, only chosen connected parts, only the edges of holes or only the outer silhouette, one side only, and a velocity / gate envelope along the outline. Old presets give exactly the same notes.
- **Text MIDI Art** (Tools → Generators): typed text drawn as notes with PlumSpirit's own single-stroke font (the same notes on every computer) — stretched to the box, fitted or a letter height in rows; filled, outlined or as one-cell strokes, bold, italic, underlined / overlined / struck through, letter spacing curves, justified lines, leading and alignment, text along a sine, zigzag or formula path or around a circle, per-letter rotation, scaling and waves, perspective, layered copies, mosaic tiles, gates following the stroke width, a palette of Subchannels, and a combined rotate / scale / flip.
- **Tumours V2 — Line / Curve Growth** (Tools → Iterations): grows bumps along the selected line exactly like Spiderweb's tumours (shape, size, length, distance, sides), drawn back as notes on the grid, with 21 functions: shape families, amplitude and profile, spacing and range, length / size / distance / asymmetry curves along the line, side policy, mirrored normals and wrapping, rotation, easing, your own path or bump formula, a motif of heights, seeded variation, a collision policy, layered copies, recursive growth, a key-aware taper, Subchannel progression and stages that grow one after another.
- **Funnel Generator** (Tools → Generators): Spiderweb's funnels in the generation box — a line leading to a wall, opening along curves, filled with spam or long notes — with 21 functions: line-to-wall construction, bends, curvature modes, formula and bend-point openings, lopsided fans, every selected note as a line, slanted or custom walls, spam gates, smooth gate tapers, gates following the curve, filling past the wall, cutoffs, nested walls, branches, density gradients, Subchannel bands, reversed or dual funnels and several funnels side by side.
- **Math Functions — Experimental** (Tools → Experimental): changes the selected notes by formulas — key, start, length, velocity, release, channel, Subchannel, groups, controllers and pitch bend — simultaneously or in order, with neighbours, chords, bars and beats, a reference track, an X / Y warp, gradients, instrument Subchannels and a list of ordered assignments; keys outside the keyboard are clamped, wrapped by octaves or dropped.
- **Patterns — Generator / Manipulator** (Tools → Experimental): repeats the selection (or a stored motif, or the notes of the track below / above) as instances shaped by templates — gates, spacing, velocity, intervals, channels, Subchannels, controllers, pitch-bend contours — placed sparse, dense, Euclidean, by a cellular automaton or with a polyrhythmic overlay, varied by permutations, mirrors, scales, time stretch and morphs. It never adds Playlist Patterns.
- **Capture Slices** (Tools → Advanced Transform): cuts the selected notes at the note boundaries of the track below (or above, or a chosen track) — they take the reference's slicing and keep their own keys; the result says how many pieces were made.
- **3D Box / Shape** (Tools → Generators): a box, pyramid, prism, octahedron, sphere or your own outline extruded, rotated and seen through an orthographic or perspective camera, drawn as edges, surfaces, corners or volume with hidden parts removed; velocity can fade with depth and Subchannels follow depth bands or faces.
- **Clip Properties → Advanced Operations:** 21 operations on the selected clips in one undo step — placement, shift, resize, window offset, loops, mute / unmute / toggle, a name template, a colour palette, linked-safe transpose, velocity, gate, time-stretch, key / start / gate / velocity expressions, Subchannel and MIDI-channel maps, a note filter, a note-index graph — in the order you choose (Check shows it).

## v1.1.2

- Fixed: a new subchannel takes the lowest free number. Deleting #2–#15 next to #1 and #16 and adding one now gives #2 (it gave #17); a gap at #5 is filled before #7. Existing subchannels, their notes, channels and names are never renumbered, and the status bar names the numbers added.
- Fixed: playing a short (for example one-bar) song or clip with Pre-Render on, the playhead stood still (or jumped to the end) while the music played — also with an external MIDI output and no SoundFont: playback was treated as finished as soon as the end had been *rendered*. The playhead now follows what you hear and stops when the end has actually been heard, in the Piano Roll and the MIDI Player.
- Fixed: with the **Conductor** selected, the Piano Roll's playhead kept jumping back into the patterns of the track selected before it (it followed that track's pattern copies), so the Conductor view repeated a few bars instead of moving through the song. The Conductor always follows the song from start to end now; a track's Piano Roll still shows its own pattern.
- In a looping clip's later repeats, or in another copy of the same (linked) content, the Piano Roll's playhead now shows where in the opened clip the music is. Playback → Play Clip from Its Start plays the clip open in the Piano Roll.
- **New Pattern without selecting clips** (FL Studio style): the ➕ button above the Track List, in the new Pattern picker or Edit → New Pattern makes an empty one-bar pattern on the active track and places it; with Paint on and no pattern chosen, a click on the empty timeline makes one on that track. Double-click it to draw its notes. A blank project is never a dead end.
- **Pattern picker** at the left of the Track List (View → Pattern Picker): search, color, a small preview of the notes and the number of instances per pattern; click to choose and paint, double-click to edit, right-click to rename, color, clone, remove or delete. The Pattern bar has previous / next buttons and the same commands; both always show the same pattern.
- Clone Pattern makes a copy with its own notes; Delete Pattern removes a pattern and its instances (it asks first, Undo restores them).
- Placing a new note sounds its pitch for as long as you hold the mouse button (like a piano key) and stops when you let go, press Esc or switch tools. Selecting, moving or resizing notes stays silent; transposed notes still sound as before.
- A track without a clip now says how to start: make a pattern (➕ New Pattern) or add a Piano Roll Clip.
- **MIDI Out** at the top of the Piano Roll while a pattern or clip is open: the track and subchannel new notes go to, their MIDI channel (1–16, one undo step; channel 10 is labelled as the General MIDI drums), the instrument (opens Instrument…) and the output (Internal SoundFont or an external MIDI device, with its state). Nothing suggests that FL Studio plugins are loaded.
- **Track List and Piano Roll side by side** (View menu): both views at once on one project, selection, transport and undo history. A click (or Tab) gives a side the keyboard; drag the line between them to resize. Off by default.
- **FL-Compatible keys and mouse** (View menu, or the new Profile switch in Help → Keyboard Shortcuts): F5 Track List, F7 Piano Roll, P Draw, E Select, D Erase, B Paint, F4 New Pattern, F2 Rename Pattern, + / − next / previous pattern, Ctrl+Shift+C Clone Pattern, and in the Piano Roll right-click on a note erases it and right-drag erases the notes it touches (one undo step); Ctrl+right-click opens the note menu. F2 Note Properties, F5 Repeat Last Tool and F7 Ghost Outlines stay in their menus in that profile. Off by default; the PlumSpirit profile is unchanged.
- **Convert MIDI to Patterns…** (Edit menu): bars whose notes repeat exactly become one stored pattern placed as linked clips. A preview shows the motifs, instances and sizes first; after Convert every note and event is checked to play exactly as before (a difference undoes it). Nothing is quantized, transposed or otherwise changed; controllers, tempo and markers stay where they are; bars a held note crosses stay as notes. Optional: offer it after every MIDI import (off by default). **Expand Patterns to Notes** turns patterns back into plain notes, also after saving. Measured: a synthetic 10-million-note file converts in 2.4 s and its project shrinks from 60 MB to 1 MB.
- **FL Studio projects keep their patterns:** each pattern is stored once per Channel Rack channel and every playlist clip becomes a linked clip of it, listed in the Pattern Picker under its FL name. The import checks the clips against the playlist's notes before using them (otherwise it keeps plain notes and says why). **FL Studio automation clips are imported as Automation Clips on the Track List** (see below): channel volume becomes CC 7, channel pitch becomes Pitch Bend and an active MIDI Out control becomes its CC, on the MIDI channels the target's notes use; every FL playlist clip keeps its position, window and length, on automation tracks (one per FL playlist track that holds them) after the instrument tracks. Tempo clips become tempo changes when their scale is confirmed by the project's own tempo. What has no MIDI equivalent (Master pitch, other plugins' parameters, switched-off MIDI Out controls) is listed in the import report with clip names and counts.
- **Automation Clips on the Track List (FL Studio style):** point-to-point automation you place on the Track List many times, like a pattern. The Pattern picker lists them (curve preview, parameter, number of placements); **➕ New Automation Clip** makes one for Control Change, 14-bit CC or Pitch Bend on a new track of its own below the active track, and Paint places it again wherever you click. Each placement shows its curve: drag a point (Alt: no snap), drag the small circle for tension, double-click the curve to add a point, right-click a point to remove it. Every placement shares the curve (one undo step changes them all); Make Unique separates one. Placements can be moved, trimmed, looped, muted and duplicated like other clips; a placement that starts inside its curve starts at the curve's value there. MIDI export writes exactly what the Track List plays (checked with an independent MIDI reader). The v1.1 Track → Automation Clip… window is unchanged.
- **The track tools under the track panel are resizable:** the Subchannel strip and the Add / Delete Track buttons have a drag handle on top. Drag it down and the track list — and the Track List timeline beside it, which used to stay empty there — gets the room; all the way down only the handle stays; double-click it to hide or show them. The height is remembered.
- Help → Track List and Clips has a new section, Patterns and FL-style work (pattern workflow, MIDI Out, side by side, FL-Compatible keys, Convert MIDI to Patterns, FL Studio projects).
- A project can hold up to 4,096 patterns (was 256). Projects with up to 256 patterns are saved exactly as before; larger pattern lists are not shown by v1.1.1 (their clips still play there).
- Lua API remains 0.2.0.

## v1.1.1

- Fixed: the Pattern bar's **From Selected Clips** button, renaming a pattern, its Color menu and Remove from Library were refused with "could not be applied because the project is busy; try again". They now work. Edit → Create Pattern from Selected Clips was not affected.
- Fixed: **Apply** and **Delete Clip and Its Events** in the Automation Clip window were refused in the same way. They now work.
- The Pattern bar stays one row however many patterns a project has: the patterns are a searchable drop-down list showing the chosen one, and the drop-down also edits, renames, colors and removes it. Instance counts are no longer recounted every frame.
- Undo and Redo now say so in the status bar when they cannot run because the project is busy, instead of doing nothing.
- The start-here README explains step by step how to make a pattern.
- Lua API remains 0.2.0.

## v1.1 (1.1.0)

- Import FL Studio projects (.flp) and Domino songs (.dms) without modifying the original file. Unsupported properties, such as VST and audio data, are listed in the import report and not recreated.
- Clips can loop. Turn on Loop from the clip menu or Clip Properties (Alt+Enter); the repeats play, export, and draw at their seams. Auto-Extend grows a clip when you draw past its end; it is one undo step.
- Clip Properties and Conductor Properties edit several clips, the starting tempo and time signature, tempo scaling, and markers in one dialog.
- Microtracks: Track → Layers… lets you split a track's notes into layers you can show, hide, lock, rename, reorder, duplicate, and delete. The active layer receives new notes. Layers play and export as the track. Projects with layers use .lup format 9.
- View → Overlap View outlines notes hidden under other notes on the same key, or the same key and channel, or every pitch. Each layer has its own color, and the counts appear in the corner. Nothing is changed.
- Patterns: make a multi-track Pattern from the selected clips, select it in the Pattern bar above the Track List, and Paint it along the timeline. Every instance shares its notes; Make Pattern Unique splits one off.
- Automation Clips (Track → Automation Clip…): Control Change or Pitch Bend curves with tension, Step/Linear/Curve, an LFO (Sine, Triangle, Pulse, Saw), and Hold/Reset ends. The clip is written as ordinary channel events and is one undo step.
- Playback → Skip Quiet Notes While Playing (velocity 1–25), off by default, for dense files. Notes are heard when transposed (Settings). Track → Instrument… sets the program and bank. A 128 Keys button fits the keyboard. Shift+click selects clips across rows, and Shift+drag paints Onion visibility. Onion: All Unmuted is new. Ctrl+V works after a musical copy on Windows.
- Lua plugin manager: search, compact Lua menu, install every example, remove all, and review permissions before granting them in bulk. The resizable track panel and settings windows are new.
- Signed updates: Help → Check for Updates installs a newer release when its `update.json` is signed with PlumSpirit's release key. It checks the signature (Minisign, Ed25519), refuses older versions, checks the SHA-256, stages the files, and asks before restarting. If the new version does not start, the old one is restored. Releases without a signature only open their page.
- Track List: Microtrack layers are drawn inside their track's clip, a pattern copy is selected as one (Alt+click selects a single clip), and Automation Clips are shown as strips you can double-click. Layers window: Isolate. Automation: 14-bit controllers and LFO rates in seconds.
- Lua API remains 0.2.0.

## v1.0.3

- Keep song time when external MIDI output falls behind. Audio Pre-Render now follows the separate Keep Every Event setting for external MIDI. Keep Every Event can wait for the destination.
- Bound the external MIDI queue, count skipped note starts and their paired releases, and report overloaded or refused output. Audio Settings separates queue lateness, platform call duration, and audio underruns.
- Move existing notes and Clips in Snap-sized steps that retain their starting offsets. Turn on Edge snapping in the Snap menu to place neighboring objects directly against one another, including off-grid edges. The temporary guide shows an exact join.
- Clear a timeline range with Escape or the ruler's × button. Escape cancels an active edit first.
- Lua API remains 0.2.0.

## v1.0.2

- Clicking a visible Piano Roll ruler position in a shifted Clip keeps that
  part of the timeline in view and seeks to the selected song position.
- On Windows, independent projects can share notes, groups, Clips, and
  compatible Event Graph points through the musical clipboard. Cut publishes
  before deleting, and paste uses the destination project's undo history.
- Cross-project paste preserves musical timing across different PPQN
  settings. See the [clipboard guide](docs/MUSICAL_CLIPBOARD.md) for
  compatibility and limits.

## v1.0.1 / Lua API 0.2.0

- Adds user-selected file streams and atomic output, native images/masks/color analysis,
  geometry and note-cell rasterization, bounded note writers and optional packed metadata.
- Adds native Group/lock access, sparse namespaced project metadata, reactive observations,
  declared plugin services and custom import/export adapters through safe worker jobs.
- Adds declarative panels/canvas, programmable graph interfaces, completed Piano Roll
  stroke input, editor overlays, font discovery/shaping/outlines/compatible color layers,
  transport services and explicit per-device MIDI input.
- Ships 22 authored examples, including Custom Graph Laboratory, Custom Drawing Studio,
  Image Art Studio and Text Art Studio. Algorithms remain community-authored Lua.
- Preserves API 0.1 declarations, native curve editing and native Draw/Paint.
- Fixes coalesced panel resize input, native picker cancellation, numeric preset
  roundtrips, and bounds for configuration and diagnostic output.
- Documents supported font presentations and the Windows hardware checks in the
  API reference and release verification record.

## v1.0-Launch (1.0.0) - 2026-10-29

An engineering milestone, not the public release. Measured on Linux in the cloud; the
Windows-only checks are listed in docs\KNOWN_ISSUES.md.

- Switching the output to OmniMIDI (KDMAPI) while playing no longer crashes (route-count
  panic); outputs open on their own threads, join at the playhead and never hold Play,
  Pause or the playhead.
- External MIDI is sent at each message's own time (the rapid "spam" tone keeps its
  rhythm); an overloaded output waits or drops counted notes, never silently.
- Project-created MIDI exports re-checked byte by byte with an SMF analyzer; single-factor
  variants for the Kiva crash are prepared for the owner's test.
- Opens MIDI files from zip, 7z, gz, xz, zst and tar archives (nested too), and damaged
  files in Compatibility Mode with every repair listed. RAR is reported, not opened.
- Selection Analytics charts (NPS, polyphony, note count, tempo) with playhead, hover,
  Follow and zoom; a compact readout with details on Alt.
- One Settings window in twelve groups, a decluttered View menu, check boxes that keep
  menus open, persistent Onion and Y-zoom defaults, Fit 128 / 256 Keys, trackpad Y zoom
  in the Track List and the Piano Roll, Smooth Follow at 100 %.
- Play Only Selected Tracks (Alt+P) and Restore All Tracks (Alt+A) without touching Mute /
  Solo; large current-track M / S. Clips selected on several tracks play their tracks.
- Onion Skin at scale: background overview, no blank or wrong frames, per-track Replace /
  Add / Remove; keyboard colours follow the roll; another program's Alt+Shift hotkeys no
  longer reach PlumSpirit shortcuts; no bounding box around grouped notes.
- Import uses every MIDI worker on big tracks (up to 1.8x faster on two cores) and shows its
  real stage; loading can be canceled from the status bar.
- Closing a busy project stops its workers at once (a 60M-note close 2-3x faster); a memory
  guard stops opening a file before the PC runs out of memory, and a project that fits
  with little room left opens in low-memory mode.
- Windows build (2026-10-30, measured on the owner's PC with a 224-million-note, 700-track
  community MIDI): a faster memory allocator (mimalloc) — closing that project takes 0.5 s
  instead of 3 s without the 130 ms freeze, the note analysis 1.5 s instead of 8.4 s, import
  1.4 s instead of 1.7 s; switching the Onion to All Other Tracks while paused or playing no
  longer stalls one frame for ~0.35 s (the keyboard colours read their key lists a piece per
  frame).
- Windows, 448 million notes (2026-10-30, the same community MIDI duplicated): Undo of a
  linked duplicate of every clip no longer freezes the window for 7 s (the note analysis
  is rebuilt in the background), and the analysis of tracks that play through clips uses
  every analysis worker; the Import Into Current Track preview of a 224-million-note file
  no longer takes 12.7 s a frame (it stops reading once its 20,000 drawn notes are shown),
  so Apply responds at once. Selecting or undoing clips over hundreds of millions of notes no
  longer marks every note on the UI thread for the Selection readout (0.56 s on Windows);
  a MIDI output that cannot keep up is reported at most once a second (the log got a line
  a frame at 1.8 million notes / s).
- Windows, 562 million notes (2026-10-30, Toilet Story 3 + Introverted + Toilet Story 3 by
  Import Into Current Track): the Apply of a 224-million-note Import Into no longer holds
  the window 5.4 s (its undo history record is written on a worker; the imported file's
  copy is freed in the background) and its Undo no longer 12.2 s (the analysis is rebuilt
  in the background on every analysis worker: 1.2 s instead of a 12.8 s single-thread
  patch). Discarded redo steps, replaced analyses and Onion tiles of notes that are gone
  are freed off the UI thread. F12 names the slowest paint and the slowest update of the
  last 120 frames with their largest parts.
- Onion Skin on many tracks (2026-10-30): changing the ghost opacity, outlines or a colour,
  or editing one track, no longer copies every other track's notes for the Onion pictures
  (1,430 tracks: 0.65 ms a step instead of 8.3 ms in the development test; 35-59 ms on the owner's PC at 562
  million notes before). F12's slowest frame is split into PlumSpirit's update, egui and
  the graphics layer (OpenGL: picture uploads vs drawing), and frames spent in a file
  dialog no longer count as slow frames.
- Kiva (2026-10-30, after the owner's run): a MIDI file exported from a project that has no
  controller, program change or pitch bend gets one Program Change 0 (the General MIDI default)
  at its start, so Kiva v1.1.18-1m's Pre-render audio engine no longer hangs on velocity-1 art
  (Settings → Import & Export, on by default; notes, velocities and timing unchanged). The
  export's Details explain Piano From Above's volume correction, which plays a song whose loudest
  note is velocity 1 at velocity 127 although the file holds velocity 1. New opt-in export option
  (off by default): a silent loudness reference — one zero-length velocity-127 note on an unused,
  muted channel — so Piano From Above plays the velocities as written.
- Help: the exact Introduction text, no fixed 2 GB promise. One README in the release
  folder; changelog, known issues, build information and legal notices in docs\ and legal\.
- Projects, MIDI files, presets and Lua plugins of earlier versions keep working. Source is
  provided without an open-source license, as requested by the owner.

## v1.0-beta2 (1.0.0-beta.2) - 2026-10-27

- Preserve stable Track colours and layering; correct Conductor Onion colours and
  consistent thin dense-note outlines. Help paragraphs and narrow-window layouts fit.
- Explicit no-Clip lockout, individual Clip selection and virtual all-Clips editing;
  cross-Track tools retain source ownership and checked song/local timing.
- Configurable Advanced Function order within supported phases, precise numeric
  entry, bulk Add Tracks with hierarchy and Undo, Accent Color, sharp corners,
  separate Note/Track preset import/export and cyclical Rainbow-16 modes.
- Player Time/Tick visualization and unrestricted finite positive typed Falling
  Time; opt-in playback-only key/velocity/reset/length/Note-Off processing.
- Profiled synth shard balancing, render lanes and event batching; persisted voice
  policies with deterministic seek/loop behavior. MIDI export remains unchanged.
- Simple Flip/Scale routes, Advanced Flip label, Chopper V2 in Iterations, Warp Tile
  Y-Flip/180-degree options, Scale Y overlap cleanup and no duplicate Edit Quantize.
- Spiderweb shared playback cursor, Track List clipboard/select/nudge/framing keys,
  independent Inspector Follow Playhead with Resume after manual navigation.
- Close Project releases project caches, textures and worker/audio owners off the
  UI thread; completion and process-memory Details explain global/allocator retention.
  Two close cycles each at 1M/10M/40M verified without working-set trimming.
- Existing project, MIDI, preset and Lua plugin compatibility retained. Source is
  provided without an open-source license, as requested by the owner. Physical
  listening/hardware acceptance remains explicitly listed in beta2 records.

## v1.0-beta1 (1.0.0-beta.1) - 2026-10-24

Invite-only community playtest beta; **not v1.0 final**. Everything from v0.9 still works;
v0.9 projects open unchanged. Requirements, evidence and what still needs a Windows
playtest: `docs/v1_0_beta1/` (SESSION_CAPSULE.md, REQ_GRAPH.toml, KNOWN_LIMITATIONS.md,
UI_ACCEPTANCE.md).

### Fixed (reports from the v0.9 playtest)

* A clip moved to another track or subtrack no longer shows 0 notes; a merged clip shows
  the merged notes everywhere (also in subtracks).
* Selection Opacity is applied by every tool's preview.
* Pause / resume no longer strikes a held note again (Audio Settings can still ask for it).
* **Strict no-edit MIDI export**: an unchanged import is written from the source file
  itself — every track, event and same-tick order kept (the duplicate tempo of
  tau2.5.9 at tick 480, the 160 RDR tempo on track 1); **Running Status Compression**
  on / off; certified on the owner's files with a streaming comparator.
* Piano Roll: never-blank dense regions while zooming / scrolling, no flicker on resize,
  flat fills with dark outlines (no gradients or shadows), stable colors and
  track-order layering, one color per keyboard key.
* Closing a huge project returns at once (projects are freed in the background).

### New

* **Lua plugins** (Lua 5.4, sandboxed, versioned API `plum`): projects, tracks / subtracks
  / folders, clips, notes in native batches, controllers, selection, timing and analysis;
  every edit Preview = Apply and one Undo step; budgets, Cancel, threads; plugin packages
  with install / update / remove, a log with redaction, settings and presets;
  **Tools → Custom** note tools with native forms; two example plugins;
  `docs/LUA_API.md`.
* **Help** (F1): a searchable guide for every feature since v0.1, Quick Start and
  first-launch orientation.
* **Settings** in one window (search, reset), **keybind editor** with export / import,
  **UI scale 30 – 175 %**, **Tab** switches Track List ↔ Piano Roll, consistent number
  boxes with − / + steppers, tooltips everywhere, American English, a calmer design with
  progressive disclosure, the **official PlumSpirit logo**.
* **MIDI output**: Internal SoundFont, Windows MIDI devices and **OmniMIDI (KDMAPI)**,
  with a safe fallback to the internal synthesizer; **two playheads** (edit / anchor and
  playback).
* **MIDI Player**: Piano From Above–style rainfall (top order, sub-pixel culling, one
  lit color per key), its own optional effects, timebase and statistics.
* **Editing**: Note Properties **Math expressions** (Experimental) and **Ranges** with
  graphs; per-point graph **smoothness** and **overshoot**; **Alt + corner free rotation**;
  **Scale Y Duplicate Notes** and Scale Y overlap prevention; **General Note Overlap
  Prevention** (off by default); **Change PPQN** (Experimental); PPQN 1 – 32,767 and
  BPM up to 60,000,000 checked honestly; **Fit 128 / 256 Keys**, Lock Fit Range and an
  optional Y zoom beyond the keys; Paste Repeat (notes) is now **Duplicate V2** under
  Iterations.
* **Track List**: Slice (Ctrl+K), Copy / Cut / Paste clips; square clips with an opaque
  header and a transparent body; the Progressor and Selection Analytics over the clips.
* **Analytics**: Selection Analytics **gate range**; the Progressor follows Track
  Mute / Solo (on by default); the MIDI Inspector zooms / scrolls its NPS / Poly charts,
  jumps to peaks and shows a **Tempo** chart.
* **Help → Save Diagnostics Report…** opens a preview: choose the sections, keep your
  user name / folders / file names hidden, then save or copy exactly what is shown.

### Faster (2 vCPU test machine, `docs/PERFORMANCE.md`)

* MIDI import on worker threads (160 RDR 2.61 → 1.57 s), export and its validation on
  workers (160 RDR 9.0 → 3.6 s; strict 3.9 → 2.1 s), `.lup` save / load on workers
  (3.0 → 1.7 s / 1.68 → 1.02 s), bulk edits at millions of notes (10M paste 1.06 → 0.80 s),
  a benchmark ladder at 1M / 10M / 100M / 250M notes.

### Not verified yet

Physical audio / KDMAPI listening, the Piano Roll manual acceptance and the 18 owner
journeys need the owner's Windows PC (`docs/v1_0_beta1/UI_ACCEPTANCE.md`); they are
labelled NEEDS_OWNER_PLAYTEST, not passed.


## v0.9 ~ Prototype (0.9.0) - 2026-10-20

Owner-directed Windows playtest and source snapshot handoff for v1.0 feedback.
Development is wrapped up at the current implementation checkpoint. Physical
listening acceptance and the remaining integration/release gates are deferred,
not declared passed. No additional test suite was run for this packaging handoff.

* Clip-based Track List, clip operations and .lup persistence, MIDI Player and
  Inspector, shared export analysis, 256-key editing and explicit MIDI boundaries.
* Revised graphs, shared tool services, expanded tools and ten generators with
  25 advanced functions each. The approved S71 Experimental removals are retained.
* Dense visualization/Onion improvements and bounded synth shard parallelism;
  prior targeted verification and A/B performance evidence remain in docs/v0_9.
* Windows app, resource metadata and source package now identify version 0.9.0.
* Source supplied as a snapshot; licensing remains undecided by the owner.


## v0.8 ~ Prototype (0.8.0) — 2026-10-05

v0.8 brings **five built-in plugins**, an **undo history that survives
restarts**, a **rebuilt note visualizer** that never goes blank or flickers, a
**stronger synthesizer** with audio settings, a choice of **OpenGL or Vulkan**,
and the owner's list of editing improvements and fixes. Everything from v0.7
still works the same way; v0.7 projects open unchanged (saving adds the v0.8
sections — folders, reference audio — to `.lup` version 5, which v0.7 reads
without them).

### New

* **Built-in plugins** (Plugins menu; credits in Help → About and each window):
  * **Spiderweb** (Alt+W) — the shape engine of Kanade Tachibana's Spiderweb
    (MIT) ported to Rust and checked against the original program (1,081 shape
    cases, 2,824 formulas equal); expanded for PlumSpirit by ouko: free
    rotation, Scale X / Y with negative values, Flip X / Y, text in installed
    fonts with bold / italic / underline / strikeout / capitals and colours per
    line or letter, fixed shape colours, Take the selected notes, share codes,
    Listen, direct paste into the Piano Roll.
  * **Image to MIDI** (Alt+I) — after arduano's ImageToMidi: palette (median
    cut, Clusterise, your own colours), transparency, ignored colours, runs with
    a maximum length or one note per pixel, rotate / flip / scale, both
    orientations; pictures are decoded with size limits.
  * **HZ-Chop** (Alt+H) — Softy107's Andromeda Lua script rewritten natively,
    every note equal to the original (Original Lua Compatibility) plus a High
    Precision mode and Replace.
  * **SAFOR — Simple And Fast Overlaps Remover** (Alt+O) — after DixelU's SAFOR
    (Apache-2.0): overlaps, sustains and overlaps, velocity threshold, with the
    original's priority rules, in O(N log N), keeping Tracks, Subtracks,
    Subchannels and groups; scopes from the selection to the whole project.
  * **Audio Reference** (Alt+R) — a WAV / FLAC / Ogg / MP3 recording played in
    sync with the song (tempo map, seek, loop, speed — 1,000 loops without
    drift), volume, mute, offset, align, waveform overview; saved in the
    project, Relocate when missing.
  * Spiderweb and Image to MIDI paste colours into **new Subtracks** or
    **Subchannels of one Track** (or existing ones), with a **signed
    Subchannel Paste Offset** and a mapping preview; one undo step.
* **Persistent Undo / Redo**: a journal per project in the settings folder
  (checksummed, repaired when damaged, compacted on request); Edit → **Undo
  History…** (Ctrl+H) jumps to any state, also after a restart; disk use,
  Compact, Clear.
* **Open File History**: File → Recent Files and the start screen (pins, Locate
  for moved files, Remove, Clear Missing, Clear).
* **Track Folders**: create, rename, collapse, drag in / out, delete keeping or
  removing the tracks; one undo step each; saved in the project, never exported.
* **Time selection on the ruler** (drag) with **Loop Selected Time** and Select
  Notes in Time Selection.
* **Visualizer**: colour-aware dense tiles built in the background, never blank
  (stand-ins while building), stable Onion **Dense / Sparse First** order,
  outlines on every ghost with **Outline Darkness** 0–100 %, 20 hand-picked
  **Track colours**, keyboard colours for every track and subchannel, playhead
  triangle and line on one pixel.
* **Renderer**: View → Renderer → OpenGL (default) or Vulkan; GPU Automatic /
  Integrated / Dedicated; automatic fallback to OpenGL, no crash loop;
  `--bench-render`.
* **Audio**: Playback → **Audio Settings…** — device, sample rate, buffer,
  Realtime / **Pre-Render**, Maximum Voices 64–4,096, audition reserve, master
  gain with a safety limiter and meters, SoundFont list and effects,
  diagnostics. Dense bursts are deferred, not dropped; anything dropped or
  clipped is counted and reported.
* **Editing**: right-click note menu with every tool, **Repeat Last Tool** (F5,
  Ctrl+F5 new seed, Shift+F5 reopen), **Mute Notes / Unmute Notes** (Ctrl+M /
  Ctrl+Shift+M), **Ctrl+X = Delete**, Y-Zoom − / + and Ctrl+Shift+wheel, toolbar
  icons, semantic editors for every list parameter (graphs, step patterns,
  swatches, points, four-corner quad, lattices) and a rebuilt curve editor,
  **Paint** revamped (subchannel offsets by time / pitch / notes + 14
  functions; the v0.7 brush is now Note Brush), Note Properties **Offset
  subchannels**, Note Repeat **Pitch offset per repeat**.
* **Selection Analytics text** customizable like the Progressor (View →
  Selection Analytics Settings…).
* Help → About lists every built-in plugin with its author, original and
  licence.

### Fixed

* **Onion Skin / visualizer blackout**: dense views no longer go blank (a
  single viewport-wide texture exceeded the GPU's maximum size).
* **Onion layer order** no longer flips between frames or while paused
  (density snapshots with hysteresis, Track id tie-break); ghost outlines no
  longer appear and disappear (a 12,000-outline cut-off was removed).
* **Keyboard colours** show every track and subtrack, not one colour per key.
* **Synthesizer**: dense passages lost up to 75–98 % of their note-ons and
  clipped; they are now deferred within 50 ms and limited, and voices go beyond
  RustySynth's 256.
* **Progressor** follows every change while paused (paste, delete, undo / redo,
  plugins, tracks, tempo); one canonical definition of every statistic, shared
  with Selection Analytics.
* **Scale** no longer duplicates notes (a remembered Fill setting); Fill only
  with Alt or the dialog's box.
* **Join** merges only one note chain (same track, pitch, subchannel, channel,
  group, mute).
* **Graph adjustments** in tool windows work (select, drag, type, add, delete).
* **Playhead** top triangle aligned with its line at every DPI and zoom.
* Track commands follow the multi-selection and folders (Delete Track, Add
  Track Below, Mute / Solo); notes can no longer be pasted into the Conductor.
* Repeat Last Tool, one-click commands and Compact History no longer freeze the
  window on big selections (background jobs); history write failures are
  reported instead of ignored.
* An unset audio sample rate / buffer was logged as invalid at every start.
* Found in the release journey: a plain click on a selected note that was off
  the Snap grid (after Humanize, Perspective …) moved the whole selection onto
  the grid (and a click on a note's edge resized it); moves and resizes now
  start only when the pointer really drags.
* Undo / Redo of an edit on several tracks (SAFOR on the project, a tool on
  selected tracks) no longer jumps to another track: the active track stays
  when it was changed.
* Points on the border of a curve or point editor (curve ends, values at their
  limits) can be grabbed at their centre, not only on their inner half.
* Menus taller than the window scroll: on a 1366 × 768 screen View → Renderer
  and CPU / RAM in Status Bar were below the screen edge.
* "Save changes?" says what Don't Save keeps: the file stays as saved, the edits
  stay in the Undo History and can be redone after reopening (settings outside
  the history are lost).

### Performance

Measured in docs/v0_8/PERFORMANCE_BASELINE.md ("v0.7 → v0.8 comparison") and
docs/PERFORMANCE.md ("v0.8"): engine measurements on 1M notes unchanged within
±5 % (MIDI import −12 %); whole-song static frames 87–97 % faster (tiles);
Onion with 2,000 tracks: slowest frame 6.0 → 2.2 ms; SAFOR on 1M notes 0.3–0.5
s; idle RAM +3–4 MB; the binary is larger (image decoders, glyph outlines,
Vulkan). PCs with ≤ 2 logical processors start with 256 voices, PCs with ≤ 3 GB
RAM with a 24 MB tile cache.

## v0.7 ~ Prototype (0.7.0) — 2026-10-02

v0.7 turns the Piano Roll into a **Black MIDI transformation environment**: 64
note tools on one Note Transformation Platform, each with a live preview, one
undo step, presets and ten advanced functions; reusable `.psc` score files;
selection analytics; track management and many fixes. Everything from v0.6 still
works the same way; v0.6 projects open unchanged (saving writes `.lup` version 5).

### New

* **Note Transformation Platform** — every tool: movable modeless window, live
  Preview (on by default; the Piano Roll can be panned and zoomed meanwhile),
  Apply = one undo step, Reset, Cancel, presets (Save / Save As / Load / Rename /
  Delete), ten advanced functions, deterministic seeds, boundary policies (pitch,
  ticks, lengths), resource preflight that refuses impossible expansions before
  allocating, subchannels preserved by default.
* **Tools** (Tools menu): Arpeggiator, Articulate, Chopper, Chord Progression,
  Chord Stamp, Claw Machine, Flam, Limit, LFO, Quantizer, Randomizer, Riff
  Machine, Level Scaling, Strum; Note Properties, Humanize, Transpose, Legato,
  Join, Group, Note Repeat, Mute, Slide; Draw, Paint, Select (drawn lassos),
  Delete, Interpolate, Slice, Snap to Scale, Flip, Duplicate, Score Stretch;
  Skew, Distort, Perspective, Warp, Shear, Twirl, Wave, Clipping Mask, Paint
  Color; 20 experimental tools (Gravity Well … Recursive Tile). Zoom tool and
  Play Selected / Scrub.
* **Note groups** (nested, named, coloured, locked, temporary, linked; kept by
  copy / paste, undo and `.lup`) and **muted notes** (never played, exported or
  counted).
* **`.psc` score files**: Save Score As, Insert Score (preview, anchor,
  subchannel mapping), drag and drop, Save Automation As.
* **Selection scale handles** with Shift snapping, **Custom Snap**, **Scale Y
  Duplicate / Fill**.
* **Selection Analytics** (F6): count, NPS, PPS, poly, Peak Poly, Unique Pitch
  Poly, Poly Area.
* **Tracks**: add / delete anywhere, multi-select, drag-and-drop reorder and
  reparenting, Alt+arrows; **Close Project**; **Onion Skin outlines**;
  **Keyboard Shortcuts** window (F1) from one registry.

### Fixed

* The Subchannels window's **+** did nothing (it edited a copy of the document).
* New subchannels get the next MIDI channel (1–16 cycling, optionally skipping
  channel 10) instead of the track's default.
* Scale / Quantize / Import Into Track / Track Properties previews no longer
  block the Piano Roll (movable windows, no backdrop).
* Tools no longer misbehave with notes at the very end of the tick range (16
  tools could overflow there); notes that would end past it are dropped and
  counted, never wrapped.
* With several tracks selected (click, then Ctrl+click), Alt+↑ / ↓ / → and
  Delete act on all of them, also when started from the current track.
* Apply on a result identical to the selection (for example Paint without a
  new stroke) says "Nothing to apply" instead of adding an empty undo step and
  marking the project changed.
* Renaming a preset to the name of another preset is refused instead of
  replacing it.
* Ctrl+Plus / Ctrl+Minus no longer scale the whole interface by accident (an
  unlisted, unsaved built-in shortcut; Ctrl+0 is Reset Zoom).
* Contour Trace and other grid tools are faster on long selections (rings
  grow from a frontier instead of rescanning the grid).

### Performance

Measured in docs/PERFORMANCE.md ("v0.7"): a 1:1 tool on 1M notes applies in
≈ 60–90 ms with 15 bytes of undo per note; previews of millions of results are
aggregated and cached; v0.6 measurements are unchanged within noise except bulk
record edits (+9–21 %, the per-note group id).

## v0.6 ~ Prototype (0.6.0) — 2026-10-01

v0.6 adds **live insight into the music**: a Progressor readout with exact
note, NPS, polyphony and PPS statistics at any position of a multi-million-note
project, piano keys that light up in the colours of the notes sounding on them,
and note audition while composing. Everything from v0.5 still works the same way;
projects and settings from earlier versions open unchanged.

### New

**Progressor (View → Progressor, on by default)**

* A small readout in a corner of the piano roll: **Notes** passed / total,
  **NPS** (notes starting in the last second of song time), **Poly** (notes
  sounding now — stacked notes on one key count separately) and **PPS** (the
  average poly over the last second).
* Exact at **any** position the moment a project is open: click anywhere on the
  ruler and the numbers are right — no need to play up to it. Paused, looping,
  seeking backwards: always the same numbers for the same position.
* Tempo changes and BPM ramps are taken into account exactly; Playback Speed is
  an audition setting and does not change NPS.
* Follows every edit (insert, delete, move, quantize, paste, undo …); after very
  large edits the old numbers are shown dimmed with "Updating analysis…" for a
  moment, never a mix.
* **Progressor Settings…**: tick the fields (also Peak NPS, Peak Poly, Peak Poly in
  the last second, Progress %, Time, Bar, BPM), or write **your own text** —
  `{nps}`, `{poly}`, … are replaced by values, everything else is shown as typed;
  position (any corner + offset), font size, alignment, line spacing, text colour
  and opacity, background, number format (40,000,000 / 40000000 / 40.0M), PPS
  decimals, what counts (all project notes, audible tracks only, or the active
  track and its subtracks) and the NPS / PPS window. OK / Cancel / Reset to
  Default; kept in the application settings (never marks a project as changed).

**Live Keyboard Colors (View, on by default)**

* While playing or paused, every piano key shows the colours of the notes sounding
  on it — from every track, subtrack and subchannel (or only audible tracks, or the
  active track: View → Keyboard Colors Show). Busy keys show the three most common
  colours plus a blend of the rest; hover a key for the number of notes.

**Note Audition (View → Note Audition, on by default)**

* Press a piano key to hear it, drag across the keys to play each one, release to
  stop. Placing a note with the Draw tool plays it briefly (View → Placed Note
  Sound Length: 100–800 ms).
* Uses the active subchannel's MIDI channel and the track's instrument at that
  position, through the SoundFont — also while the song plays, without ever
  cutting a note of the song, and for muted tracks too. Stops when the window
  loses focus or a dialog opens. The SoundFont loads on the first click if needed.

### Improved

* The developer overlay (F12) shows the analysis memory and the audio device's
  callback size.
* Playback keeps at least two device callbacks of audio buffered (devices that ask
  for large buffers no longer starve).

### Performance

* The analysis costs about **3 bytes per note** for a dense project (under 1 byte
  for chord stacks; nothing while the Progressor and keyboard colours are off) and
  answers any position in **2–3 µs** at 1M and 5M notes, with 1 or 1,000 tracks.
  Typical edits update it in about a millisecond. See docs/PERFORMANCE.md.
* No measurable change to existing operations (A/B against v0.5).

### Known limitations

* Note audition always uses the internal synthesizer, also for tracks routed to an
  external MIDI output.
* Peak fields are computed in the background the first time they are shown.

## v0.5 ~ Prototype (0.5.0) — 2026-10-01

v0.5 starts the deeper development arc: tracks can now hold **subchannels** and
**subtracks**, MIDI import keeps a file's real structure, and every batch edit is
**previewed before it changes anything**. Everything from v0.4 still works the
same way; projects from v0.2, v0.3 and v0.4 open and are converted.

### New

**Subchannels: unlimited note groups inside a track**

* Any number of subchannels per track (1, 17, 1,000 …), each with its own
  colour and its own real MIDI channel (1–16) for new notes. Several subchannels
  can share a MIDI channel; PlumSpirit keeps them apart.
* **Subchannel strip** under the track list: the current subchannel and its MIDI
  channel, swatches for the first 16, **+** to add one (right-click **+** →
  *Add Subchannels…* to add many in one undo step) and a **#** field to jump to a
  subchannel by number (it offers to create one that does not exist).
* **Song → Subchannels…**: a searchable list of all of them (stays fast with
  thousands) with note counts — make current, rename, change MIDI channel
  (optionally moving its notes), select its notes, delete it with its notes
  (asks first), or move the selected notes into it.
* **Edit → Move Selected Notes to Subchannel…** regroups notes in one undo step.
* New notes go into the current subchannel; switching subchannels never
  recolours or moves existing notes.
* Copy / paste keeps each note's subchannel; pasting into another track creates
  the missing subchannels once.

**Subtracks: tracks inside tracks**

* Right-click a track → **Add Subtrack** (Ctrl+Shift+T) or **Add Subtracks…**
  (any number, one undo step). Subtracks can have their own subtracks, as deep as
  you like.
* Each subtrack is a full track: notes, events, subchannels, Track Properties,
  Mute / Solo, Onion Skin source.
* The track list is now a tree with ▸ / ▾ arrows. Collapsing a parent only hides
  rows — collapsed subtracks still play and export. The list stays smooth with
  thousands of rows.
* Deleting a track says how many subtracks and notes go with it and is one undo
  step. Right-click a parent for **Mute / Unmute / Solo Track + Subtracks**.
* The Conductor stays pinned at the top and can never be nested.

**MIDI import keeps the file's structure**

* Every MIDI track opens as a track; a track whose notes use several MIDI
  channels gets one subchannel per channel (single-channel tracks keep one).
  PlumSpirit never invents hierarchy a file does not contain.
* After opening, the status bar and **Details** show the mapping, for example
  *"Source MIDI: 3 track(s), 4 MIDI channel(s) used, 4 note(s). PlumSpirit
  result: 3 top-level track(s), 5 subchannel(s), 0 subtrack(s)."*
* Files exported by PlumSpirit come back exactly: subtracks, subchannels, names
  and every note's subchannel. If another program changed the file, that data is
  ignored safely and the status bar says so.

**Import MIDI Into Current Track** (File menu, Ctrl+Shift+I)

* Merges another MIDI file into the active track without replacing the project:
  * **Source tracks as subtracks** — each source track becomes a subtrack;
  * **Source tracks as subchannels** — each (source track, MIDI channel) pair
    becomes its own subchannel, so two tracks that both use channel 1 stay
    apart. Notes keep their real MIDI channels.
* Insert at the beginning or at the edit cursor.
* Exact PPQN conversion (for example 480 → 960); any rounding is reported before
  you apply.
* Conductor policy: **Keep** the project's tempo map (default), **Merge** the
  file's tempo / time signatures / markers (conflicts listed), **Replace**, or
  **Ignore**.
* Shows a summary and the notes to be added before Apply. Apply is one undo step;
  Cancel leaves the project, the undo history and the "unsaved" mark untouched.
  SMPTE and Format 2 files are refused with an explanation.

**Preview before Apply (on by default)**

* Scale X / Y, Quantize, Track Properties corrections, typing a new Gate or Vel
  for selected notes, and Import Into Track show their result in the piano roll
  before anything changes: changed notes as highlighted ghosts, notes that would
  stop sounding as red outlines, plus a short summary ("6 of 6 note(s) change")
  or the reason Apply would be refused.
* Updates live as you change values. Huge selections stay smooth: only notes near
  the view are drawn, and the full check runs in the background.
* Cancel changes nothing. What you previewed is exactly what Apply does, as one
  undo step.
* **View → Preview Batch Edits** (or the checkbox in each dialog) turns it off;
  Apply works the same without it.

**Onion Skin**

* **Ghost Opacity** from 0 to 100 % (slider or typed). At 100 % ghosts are fully
  opaque but slightly thinner, and they still can never be clicked or edited.
* **Layer order**: Project order, **Dense First** (the track with the most notes
  is drawn in front) or Sparse First, measured over the notes in view (default)
  or the whole track. This only changes drawing order, never the track list.
* Ghosts keep each subchannel's hue. Subtracks can be ghost sources.
* Opacity, layer order and sources are saved in the project.

**Playback and status**

* **Follow Position**: while playing, the view now keeps the playhead around the
  **middle** of the piano roll by default (v0.4 waited until the playhead was
  three quarters of the way across). **View → Follow Position…** sets 0–100 %;
  it is saved in your settings, not in the project.
* **Live Conductor BPM**: the Conductor row shows the BPM at the playhead
  (playing or paused) or at the cursor (stopped), including inside tempo ramps.
  Playback Speed never changes it; the tooltip mentions the speed.
* **Operation timings** in the status bar: "Last: Saved project — 23 ms",
  "Export failed after 2.17 s", "Import cancelled after 5.93 s". Running jobs
  show their elapsed time. Timed: open, save, import, export, Import Into Track,
  SoundFont loading, batch edits (paste, delete, quantize, transforms, add tracks,
  subtracks and subchannels), Select Range and subchannel selection. Single
  clicks and drags are not listed. **View → Recent Operations…** shows the last 20.

**MIDI export**

* The track tree is written flat and in order (parent, then its subtracks).
* Every note keeps its real MIDI channel; no channel number outside 1–16 is ever
  written, however many subchannels a track has.
* When several subchannels of a track share a MIDI channel, the export dialog can
  keep them apart in extra MIDI tracks ("layers", on by default) and add
  PlumSpirit data that other programs ignore and PlumSpirit uses to restore
  everything. The dialog explains the result before you export.
* Subchannel colours are PlumSpirit display only and are never written into MIDI.
* Projects with no subchannels or subtracks export **byte-for-byte the same** as
  v0.4.

### Changed

* **Project format**: `.lup` version 4 (track tree, subchannels, each note's
  subchannel, the new Onion Skin settings). v0.2, v0.3 and v0.4 projects open and
  are converted; saving writes version 4, which **older PlumSpirit versions
  cannot open**.
* **v0.4 projects** open as top-level tracks, and each track gets one subchannel
  per MIDI channel its notes use, so they look, play and export as before.
* **Note colours**: each subchannel has its own hue (subchannel 1 keeps the
  familiar colour); velocity still sets the saturation, and velocity 1 stays
  visibly coloured. The velocity lane uses the same hues.
* **Track Properties → Channel** is now the active subchannel's MIDI channel.
* Unnamed tracks keep their numbers when subtracks are added ("Track 2" stays
  "Track 2").
* New shortcuts: **Ctrl+Shift+T** (Add Subtrack), **Ctrl+Shift+I** (Import MIDI
  Into Current Track).

### Fixes and polish

* Dialogs settle their size as soon as they open, so nothing shifts under the
  mouse on the first move.
* The Export dialog keeps a fixed height, so checkboxes no longer move when an
  option changes the text below them.

### Performance and memory

Measured on a 2-vCPU Linux VM (release builds); details and commands in
`docs/PERFORMANCE.md`.

* Memory per note is unchanged for tracks that use one subchannel (20.24 bytes vs
  20.23 in v0.4). Tracks using several subchannels add 1 byte per note (2–4
  bytes only beyond 255 / 65,535 subchannels). No per-note objects were added.
* Preview never copies notes: previewing 1,000,000 selected notes adds 0.0 MB.
* 1,000 subtracks in one step: 0.24–0.33 ms. Ranking 1,000 Onion sources for
  Dense First: 0.08 ms.
* Importing a 1M-note file into one track: about 30 ms to prepare; Apply and
  Undo are instant for the subtracks mode.
* Cost to know about: `.lup` files with multichannel tracks are about 14 % larger
  and save about 28 % slower (≈ 25 ms more per million notes).

### Known limitations

* At extreme zoom-out, Onion ghosts are drawn in the track colour only;
  subchannel hues appear when zoomed in.
* Notes that start on the same tick in different export layers of one track may
  come back in a different order among themselves after a MIDI round trip (every
  note, time, channel and subchannel is kept).
* Opening a MIDI file shows its mapping afterwards rather than asking first;
  Import Into Current Track, which changes the open project, has full Preview.
* Conductor tempo points have no separate preview (they are edited directly and
  undoable).

### Testing

* 368 fast tests and 16 heavyweight stress tests pass (including 5,000,000 notes
  over 256 subchannels, 1,000 nested subtracks, and 1M-note Import Into Track and
  Preview). `cargo fmt` and clippy are clean.
* The full 78-step v0.5 workflow (contract §255) was run in the GUI on Linux; see
  `docs/TESTING.md`.
* Still to check on Windows by hand: items 22–30 of the manual checklist in
  `docs/TESTING.md` (native dialogs, WASAPI audio, Helvetica).

### Build

`PlumSpirit.exe` 0.5.0 (10,748,416 bytes, SHA-256
`786e9d2f2320ab2ccfa8b651697c02b4c437587b6c77de6e09b259134ba526c0`), built
2026-10-01 from commit `1f147e0` on branch `v0.5-dev`. Cross-compiled on Linux for
`x86_64-pc-windows-gnullvm` with llvm-mingw 20260922 (UCRT), the Rust 1.95.0
standard library built from source and LLVM's libunwind linked in; it needs only
DLLs that ship with Windows 10 and 11 (including the Universal C Runtime). A native MSVC build (`cargo build --release` on Windows)
gives an equivalent program.
