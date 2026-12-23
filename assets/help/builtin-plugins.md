# Built-in Plugins

Three plugins are part of PlumSpirit (nothing is downloaded). Open them from the **Plugins**
menu. Each window shows its original author and license (also in {cmd:ShowAbout}), previews
before anything changes, applies as one Undo step and remembers its settings.

Spiderweb's features live in PlumSpirit's own tools now (no separate window; where one
differs from a PlumSpirit feature with the same purpose it is tagged **Spiderweb** — see
Spiderweb Features in PlumSpirit): the
**Custom Shape Drawer** and the **Custom Shape** generator (drawn shapes, open strokes,
Nested Fill, Ripples, tiles, morphs), the **Funnel** generator, **Recolor** (Shuffle, Scatter, Clumps), **Gate Shaper** (Fill gaps, Gate-aware
flip, Run trim, Wrapped slices, Sustain, Gate extend / subtract, Channel per strip, Fold
Subchannels), Strum, Chop, Claw Machine, Tumours and the shape, text and line generators;
Spiderweb Notes and Domino's copy format work on the Windows clipboard. *Spiderweb: original
by Kanade Tachibana (MIT), ported and expanded for PlumSpirit by ouko.*

* **Image to MIDI** — open a picture (PNG, JPEG, BMP, GIF, WebP, or drop it on the window):
  it is fitted to a key range, its colors reduced to a palette, and each color becomes a
  subtrack or a subchannel. *After ImageToMidi by arduano.*
* **HZ-Chop** — chops each selected note into short notes whose length follows the
  frequency of its key. *Original by Softy107, rewritten natively.*
* **SAFOR — Simple And Fast Overlaps Remover** — removes doubled notes on the same tick and
  key, cuts sustains under overlaps, and removes quiet notes, for the selection, a track,
  the selected tracks or the whole project. *After DixelU's SAFOR.*

Big jobs run in the background with a Stop / Cancel button. For community plugins written
in Lua see [Lua Plugins and Custom Tools](#lua-plugins).
