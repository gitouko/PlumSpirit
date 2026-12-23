# Generators

Generators make new notes without a selection: **Tools → Generator**, with five Simple ones
(Lines, Rectangle / Square, Circles, Arcs / Curves, Polygons) and five Advanced ones (Custom
Shape, Parametric Equation, Fractal / L-System, Harmonic / Spirograph, Procedural Growth /
Topology). Each opens a tool window with Preview, Apply as one Undo step, Cancel, Reset and
presets, like every tool ([Note Tools](#tools)).

## Where the notes go

* **Place** — at the edit cursor with a **Length**, inside the ruler's **time selection**,
  or inside the **selected notes' box** (their time span and pitch range).
* **Lowest / highest pitch** — the box's key range (in the project's keys).
* **Resolution** — the grid every generated note starts and ends on: the Piano Roll's Snap
  (the default), a note value or ticks.
* **Velocity**, **Gate** (how much of each grid step sounds), **Subchannel**.
* **Seed** — only on generators that draw random values.
* **Keep the selected notes** — off, the generated notes replace the selection.

The notes go into the active track, or into the clip you opened.

## Text MIDI Art fonts

**Font** picks the typeface: **PlumSpirit Line** (built-in, single-stroke, the same notes on
every computer) or an installed family. Click the font's name to open the list, type to
search, hover or use the arrow keys to preview the highlighted font with your text, and click
(or press Enter) to choose it. An installed font is drawn as filled letters: Outline-Only
keeps their edge, Stroke Skeleton their outline one cell wide, and Stroke width sets only the
underline, overline and strike-through. The same font file always makes the same notes; a
preset whose font is missing on this computer is drawn with PlumSpirit Line and says so.

## Size and safety

A generator counts the notes it would make before it makes any, and the window shows the
estimate. There is no built-in limit. A result is never cut short: when it does not fit in
memory, or passes a limit you switched on in Settings → Performance / Memory, nothing changes and the
reason is shown. Every generator has 25 advanced functions; hover over a control for what it does.

## Formulas

Parametric Equation and some functions take formulas (`x(t)`, `y(t)`, polar or cartesian).
Formulas run in PlumSpirit's own sandbox: numbers, variables and math functions only.

### Attributes in one line (v1.4)

**Attributes (one line)** holds named formulas separated by `;` — `name = formula`, each name
at most once:

| Name | Unit | Meaning |
|---|---|---|
| `x`, `y` | box fractions (0–1) | replace the Formula's curve when no function is on (a parametric curve) |
| `vel` | 1–127 | velocity of the note that starts there |
| `gate` | 0.01–1 | the part of each note kept |
| `sub` | 0–4095 | Subchannel offset added to the brush's Subchannel |

`x` and `y` read `t`, `i`, `n` and the constants; `vel`, `gate` and `sub` read the point's
`t`, `x` and `y` (`p` = `y`). Lines take the value where each segment starts (different values
never merge into one note); a function's notes take their own; filled regions take one value
per row. Values outside their range are clamped. Copy-ready examples:

* `vel = 20 + 100*t` — a crescendo along the wave.
* `vel = 64 + 50*sin(2*pi*t); gate = 0.5 + 0.5*abs(cos(2*pi*t)); sub = floor(8*t)`
* `x = 0.5 + 0.4*sin(2*pi*t); y = 0.5 + 0.4*cos(2*pi*t); vel = 30 + 90*t` — a loop.
* With Inequality Filled Region on: `vel = 10 + 100*y` — louder toward the top.

## Custom Shape Drawer (v1.4)

Tools ▸ Generator ▸ **Custom Shape Drawer…** (or **Drawer…** in the Custom Shape generator)
draws shapes on a board of their own. The generator fits them to the box defined by
**Place**, the length and pitch controls, or the selected notes.

Open a library drawing or draw one on the board, then select **Use as fill tile** to repeat it
inside the current Custom Shape. The generator's **Tile** menu also offers built-in drawings.
A tool preset keeps its own copy of a tile from the Drawer.

* **Tools**: Select (V), Slice (K), Lasso (J), Eraser (E), Line (L), Polyline (P), Freehand (F),
  Curve (C), Arc (A), Square (S), Circle (O). Drag a stroke out, or click where it starts and
  where it ends; a polyline ends with a double-click, right-click or Enter (clicking its first
  point closes it; Backspace takes the last point off); an arc is three clicks (start, a point
  on it, end). Ctrl makes squares and circles even. Points stick to other strokes: to their
  points first, then to where two lines cross, then to where a line crosses the grid, then
  anywhere along a line (a purple ring shows where); away from lines they snap to the grid.
  Shift draws freely.
* **Select** picks strokes (Ctrl adds), drags them (in grid squares; Shift: freely) or their
  points and curve handles; drag on empty space for a box. **Slice** cuts every stroke a line
  crosses (closed ones only when it goes right through); **Lasso** cuts along a loop and picks
  what is inside (its ▾: drag a loop, or Polygonal — click the corners; Enter, right-click or
  the first point closes; with Mirror on the mirrored loop cuts too); **Eraser** removes a clicked stroke or every stroke a box touches.
* **Mirror** gives every new stroke copies across the middle (Horizontal, Vertical, Both).
  Strokes that meet end to end count as one outline (two halves make a whole heart); loose ends
  show red, and the generator's Fill closes them straight.
* **Layers** lists the strokes (the last on top): show / hide (hidden strokes are left out),
  lock, rename, move up or down, delete, flip, turn, duplicate; a picked freehand stroke has
  **Smooth** (0–100): a wobbly loop becomes a circle, ellipse, square, rectangle or polygon,
  a wobbly line straight lines (the drawing is kept, 0 brings it back). **Deform** bends the drawing
  live (Turn, Twist, Bulge, Ripple). **Tracing picture** shows a picture faintly under the
  board to draw over (never saved). Ctrl+Z / Ctrl+Y undo and redo.
* **Shape library**: Save keeps the drawing in the `shapes` folder of the settings folder
  (a name already used asks before replacing); Open, New, Rename and Delete… (asks first).
  Folders keep the library tidy: New folder makes one inside the chosen folder, Save puts a new
  shape in the chosen folder, Move here moves the picked shape there, and an empty folder can be
  deleted.
  Share copies the drawing or its library line as text, or as a Spiderweb share code; Import takes
  any of them back (a Spiderweb drawing code or shape file text too).
* **Use on the piano roll** sends the current drawing, including unsaved edits, to the Custom
  Shape preview in its current box. **Resolution** controls generated note boundaries. When
  set to **Snap**, it follows Piano Roll snap and uses a sixteenth-note grid with Snap off.
  Apply adds the generated notes in one Undo step with **Keep the selected notes** enabled.
  A library contour starting with `~` is open. Drawn shapes may have up to 16,384 points.
* **Outlines over fill** in **Spiderweb Shape Engine** adds the colored strokes to Fill or Spam.
  The generator trims the fill where a stroke occupies the same key and time on the resolution
  grid. At stroke crossings the higher color slot takes precedence. The target track uses its
  existing Subchannels beginning at the generator's base position.

## Hz Bass Generator (v1.4)

Tools ▸ Generator ▸ **Hz Bass Generator** fills the generation box with spam so fast that its
repeats sound like a tone (Spiderweb's Hz bass). Every key of the box repeats once per wave of
the **Tone key** (33 = A1, 55 Hz; **Tone cents** tunes it), so the box sounds as one low note.
The waves are worked out for the song's tempo at the box start (or the BPM you set) and sit
on one grid from tick 0, so they are not moved to the resolution grid.

* **Whole-Tick Gates** makes every repeat a whole number of ticks (steadier, a little off);
  **Auto Gates** only while that stays within the cents you set.
* **Tones From Selected Notes**: every selected note is a tone (its key, start and length);
  nothing sounds between them. **Slides Between Tones** glides one tone into the next when
  the gap is short (with no selection, the box's tone slides to another key half-way).
  **Parallel Tone** adds a second tone some keys away (a chord).
* **Effects** (Spiderweb's synth lines): Slant, Groups, Off Pitch, Noisy, Vibrato and Pitch
  Bend change where the keys hit in each wave (the timbre); Volume, Sweep, Wah, Tremolo and
  Octave change how hard; Sine, Square, Saw and Triangle hit several times a wave, shaped like
  that wave (fewer overtones, more notes). Each goes from its start value to its end value over
  the box, or rises and falls every few beats (**Repeat every**, like an LFO); the repeating
  effects' strength can grow or fade over the box.
* A tone too high for a long box is refused before anything is made (lower the key, shorten
  the box or use fewer keys). Hear it with the normal playback; nothing extra is installed.

