# Limits

Since v1.5.0 editing has no built-in ceiling for note count, clipboard size or musical
duration. What an operation can do depends on the memory the PC has left. When that is
not enough, the operation stops before the project changes and says so.

## Optional limits

Settings → Performance / Memory. All are off by default and work
independently. An operation past an enabled limit is refused before anything changes, and
the message names the limit.

| Setting | Counts | Suggested value |
|---|---|---|
| Limit notes read by one operation | notes the operation reads (the notes in scope) | 20,000,000 |
| Limit notes made by one operation | notes the whole operation makes | 50,000,000 |
| Limit notes in one copy or paste | notes of the whole copy, cut or paste | 4,000,000 |
| Limit the size of one copy | unpacked musical data | 64 MB |
| Limit the duration of one copy or paste | beats from the first start to the last end | 40,000 |

They never affect rendering, playback, opening or saving. Preview rendering has its own
settings, which only choose how much of a preview is drawn.

## What replaced the fixed ceilings

| Up to v1.4.2 | Now |
|---|---|
| Tools and generators: 50,000,000 output notes | memory |
| Edits in scope: 20,000,000 source notes, context notes cut at 1,048,576 or 20,000,000 | memory; all context is read |
| Musical clipboard: 4,000,000 notes, 64 MB | Windows and memory |
| Undo: an edit whose undo data passed the budget (RAM / 16, 64 – 512 MB) could only be applied without undo | the newest step always stays; older steps keep to RAM / 16 |
| Funnel and Hz Bass generators: 4,000,000 notes; Image to MIDI: 20,000,000; Repeat Clips: 50,000,000 | memory |
| Spiderweb: 5,000,000 or 20,000,000 chopped notes, 20,000,000 along a path, 2,000,000 taken from the Piano Roll | memory |
| Repeats 1,048,576 per note, slices 4,096 cuts per note | the note's own length |
| Quantize elastic grid, Randomizer cells, Claw periods, captured slices: 4,194,304 | memory |
| Scramble slices 1,048,576, Particle emissions 1,048,576 per note | memory |
| Pattern search: 4,194,304 windows | memory |
| Score files: 50,000,000 notes or points | memory |

An automatic preview is held back when its estimate exceeds the free memory, or when a
generator would make more than 50,000,000 notes. Apply still tries.

## Limits that remain

**Formats.** MIDI: 128 keys, 16 channels, 28-bit delta times (longer gaps are bridged),
PPQN 32,767. Domino's clipboard: tick 2,147,483,647, 1,000,000 notes. Spiderweb Notes:
1,000,000 notes. `.lup`: 65,535 tracks per folder tree, 1,048,576 clips, 1,048,576 groups.

**Untrusted input.** Readers of foreign files, archives, updates and the clipboard bound
what a small file can make them allocate (`DecodeLimits`, `interop/spwb.rs`,
`archive/mod.rs`, `app/updater.rs`).

**Lua plugins.** The sandbox allows a script 50,000,000 output notes, bounded batches,
time and memory (`docs/LUA_API.md`). Removing 1,000,000 notes or more asks first.

**Shape detail.** Generators, Tumours and Spiderweb shapes bound the points, segments or
grid cells of a single outline (for example 10,000 copies along one Spiderweb path, 20,000
tumours per side, 4,194,304 cells of a Tumours field). These set how finely a curve is
sampled, not how many notes come out.

**Structure.** One Paste Repeat makes up to 100,000 copies, one Repeat Clips up to
1,000,000 new clips.

**Drawing and sound.** Viewport, texture and voice budgets keep the window and the audio
thread on time. They never change the project.

Before adding a constant that caps a count, ask the system for the memory instead
(`plumspirit_engine::memory`), and stop with a sentence when it is not there.
