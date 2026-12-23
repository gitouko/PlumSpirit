# Spiderweb Features in PlumSpirit

From v1.4 PlumSpirit is a **community-based Black MIDI editor**: besides its own tools it
brings in what the Black MIDI community uses elsewhere, starting with the features of
**Spiderweb** (by Kanade Tachibana, MIT license; credited in {cmd:ShowAbout}). They live in
PlumSpirit's own tools — there is no separate Spiderweb window — and where PlumSpirit already
had a feature for the same purpose, both stay: pick the one whose result you want.

## Labels

A feature that came from Spiderweb carries a small **Spiderweb** tag in its tool window (beside
the function, or under the tool's description). Hover over the tag: it names PlumSpirit's own
similar feature and what is noticeably different. The same list follows.

* **Strum ▸ Spiderweb strum rules** (Spiderweb's Strum) — like PlumSpirit's Strum's own functions (n01 – n11). One note of each chord stays put and the others move by steps that grow or shrink by a tension; PlumSpirit's Strum spreads the whole chord by its direction and curve settings.
* **Claw Machine ▸ Spiderweb claw rules** (Spiderweb's Claw machine) — like PlumSpirit's Claw Machine's own functions (n01 – n11). Works in periods (a chosen slice of every period thrown away) or keeps / drops whole notes, keys or chords in turn; PlumSpirit's Claw Machine picks notes by its own grab patterns.
* **Chopper ▸ Spiderweb chop rhythm** (Spiderweb's Chop) — like PlumSpirit's Chopper's own functions. A named rhythm (Even, Swing, Gallop, Triplets …) repeats from each note's start, touching notes counted as one; PlumSpirit's Chopper cuts by its grid and density settings.
* **Duplicate ▸ Spiderweb copy along a path** (Spiderweb's Copy along a path) — like PlumSpirit's Duplicate n05 Along a path. The path runs through points B – E and the copies' corner slides from point to point (half copies fill the turns, Subchannels per copy, flips, which copy stays on top, bent stretches, a Speed curve, growing and turning copies); n05 follows a drawn curve at a fixed spacing.
* **Lines ▸ Wide Pen** (Spiderweb's Thickness (wide pen)) — like PlumSpirit's Lines c04 Line Thickness. One note per covered key for as long as a round (or flat-ended, tapered) band covers it, wider in time on steep parts; c04 stacks copies of the line on neighboring rows.
* **Lines ▸ Glissando Run** (Spiderweb's Glissando) — like PlumSpirit's Lines c20 Scale/Pitch Snap. Only the picked keys sound, one short note each in the order the line crosses them; c20 snaps every note of the line to the scale.
* **Custom Shape ▸ Nested Fill** (Spiderweb's Nested fill) — like PlumSpirit's Custom Shape c10 Configurable Fill Strategy. The inside is filled with smaller copies of the shape (or even bands), each step on its own Subchannel; c10 fills with patterns of the cells.
* **Custom Shape ▸ Spiderweb Shape Engine** (Spiderweb's Custom shape (outline, fill, spam, outline spam) and its Tiles) — like PlumSpirit's Custom Shape c08 Filled Generation and c22 Repeat / Tile. Notes come from Spiderweb's own row rules (rounded row edges, the spam gate's ends and start), in the generation box with the generator's velocity, and its Tiles repeat another drawing cut at the outline, a Subchannel per tile; c08 fills and c22 repeats the whole shape on PlumSpirit's Resolution grid with its other functions.
* **Custom Shape ▸ Ripples** (Spiderweb's Ripples) — like PlumSpirit's Custom Shape c10 Configurable Fill Strategy. Rings grow from the shapes drawn inside the outline out to it, a Subchannel per ring; c10 fills the whole inside alike.
* **Custom Shape ▸ Shape A→B Morph (spacing, Subchannels in turn)** (Spiderweb's Add between) — like PlumSpirit's Custom Shape c24 Shape A→B Morph (PlumSpirit's own). The morph is PlumSpirit's; its Spacing and Subchannels in turn follow Spiderweb's Add Between. Add Between's hand-made key steps and open-line pairs are not part of it.
* **Gate Shaper ▸ Fill gaps** (Spiderweb's Fill gaps) — like PlumSpirit's Legato. Each note runs to the next start on its key (or the next note anywhere), with Spiderweb's choice for notes starting together; Legato joins by its own reach and overlap settings.
* **Gate Shaper ▸ Gate-aware flip** (Spiderweb's Gate aware flip) — like PlumSpirit's Advanced Flip. Each key row is reversed with the gaps between notes kept as gaps (velocities can stay in place); Advanced Flip mirrors the notes themselves.
* **Gate Shaper ▸ Wrapped slices** (Spiderweb's Trim shape (Wrapped slices)) — like PlumSpirit's Slice. Each key row's run is cut into slices that take Subchannels in turn; Slice cuts the notes at lines you draw.
* **Gate Shaper ▸ Sustain** (Spiderweb's Sustain) — like PlumSpirit's Legato. Notes hold until the next note on the key (or a fixed gap / longest hold), as a sustain pedal would; Legato only closes gaps.
* **Gate Shaper ▸ Gate range** (Spiderweb's Spam gate Range) — like PlumSpirit's Chopper. The gate goes from one length to another across the notes along a graph (every whole-tick gate an equal share), in time or by keys; Chopper cuts with one grid.
* **Gate Shaper ▸ Gate-sensitive merge** (Spiderweb's Gate sensitive merge) — like PlumSpirit's Join / Glue. A whole group (track or Subchannel) slides key row by key row until it meets the others' notes; Join / Glue joins touching notes into one.
* **Gate Shaper ▸ Mould (cut by notes)** (Spiderweb's Cut with this shape) — like PlumSpirit's Clipping Mask. The first group's own notes are the walls (key by key, slivers under a quarter dropped); Clipping Mask cuts with a drawn outline.
* **Tumours V2 ▸ Spiderweb note raster** (Spiderweb's Tumour) — like Tumours V2's own step raster. The grown line is Spiderweb's tumour path either way; with this on its notes are exactly Spiderweb's (one note per key row the line crosses), off it is drawn on PlumSpirit's step grid.
* **Paint V3** ▸ **Liquify Colors** (Spiderweb's Recolor ▸ Liquify) pushes, twirls, pinches or bulges Subchannel colors under the brush. Restore and Smooth work on the previous drags. Freeze holds spots in place. Apply commits the current brush result. Spiderweb keeps the color map with the shape.
* **Paint V3** ▸ **Recolor** (Spiderweb's Recolor) shuffles, scatters, clumps or stirs Subchannel colors. PlumSpirit's Paint Color sets colors by brush or rule.
* **Hz Bass Generator** (Spiderweb's Hz bass) — like PlumSpirit's HZ-Chop (built-in plugin). Makes the Hz bass from a tone, key and cents with gates and slides as Spiderweb does; HZ-Chop chops existing notes into Hz.
* **Funnel Generator** (Spiderweb's Funnels). Follows Spiderweb's funnel as it was in Spiderweb 1.4, with PlumSpirit's own options added (its gate steps follow the older gate0 / gate1 rule); funnels in Spiderweb 1.8.3 projects open with 1.8.3's gate Range, except Hz bass funnels.

Other Spiderweb features without a PlumSpirit twin are simply part of the tools: the
**Custom Shape Drawer**, Run trim, Gate extend / subtract, Channel per strip and Fold
Subchannels in **Gate Shaper**, **Follow the melody** in Visual BPM Manipulation, Spiderweb
Notes and Domino copies on the clipboard, and **File ▸ Export Domino Song (.dms)…**.

## Opening Spiderweb files

{cmd:Open} (or dropping the file on the window, or opening it with PlumSpirit from Windows)
opens Spiderweb's files directly:

* **Projects** (`.spwb`, and older plain `.json` projects): the shapes are made into notes by
  PlumSpirit's port of Spiderweb's note engine, with the tempo line and time signatures. What
  the port does not make is listed in the import report. Spiderweb 1.8.3's Glissando run
  shapes open as their runs of notes (copies above and below, Line and Smooth timing); shapes
  turned after their note pages, tilted Wrapped slices and gate Ranges along each key row or with
  Exact ends are made too.
* **Shape files** from Spiderweb's shape library (`.json` with a name and strokes): they open in
  the **Custom Shape Drawer** (Save keeps them in PlumSpirit's library; area colors are not
  brought along).
* **Share codes** (`SPIDERWEB1:` …): a code of copied shapes pastes into the Piano Roll as their
  notes; a code of a drawing goes into the Drawer's Share ▸ Import box, and **Copy Spiderweb share
  code** there makes one of your drawing for Spiderweb's drawer.

Not part of PlumSpirit by the owner's choice: Spiderweb's 31-EDO tuned playback and the
overlay that draws on Domino's window (copy and paste through Domino's clipboard instead).
