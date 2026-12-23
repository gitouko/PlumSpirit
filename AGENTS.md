# Working on PlumSpirit

PlumSpirit is a Black MIDI editor for Windows x64, written in Rust. Projects hold
millions of notes, on ordinary PCs. This file is the one guide for anyone, human or
agent, who changes the source.

The owner's *Development & Vibecoding Protocol* sets how work is done and what needs
the owner's approval: new or upgraded dependencies, license changes, new features,
incompatible formats or APIs, publishing. A version's development prompt sets its
scope. Older prompts and planning files live in the Git history only; they are not
instructions.

## Layout

| Path | Contents |
|---|---|
| `crates/plumspirit_engine` | Document model, MIDI and `.lup` files, editing, tools (`transform/`), undo (`history.rs`), playback scheduling, statistics, foreign formats (`interop/`), the Spiderweb port. Standard library only; `unsafe` is forbidden. |
| `crates/plumspirit` | The program: egui windows (`app/`, `ui/`), Piano Roll (`piano_roll/`), audio (`audio/`), Lua host (`lua/`), settings, Windows integration (`platform.rs`). |
| `third_party` | Two patched crates; each folder says what differs and why. |
| `docs` | `LUA_API.md` (public contract), `MUSICAL_CLIPBOARD.md` (format), `LIMITS.md` (every remaining limit and its reason). |
| `tools` | `package.py`, `bench.py`, `build_windows_gnu.sh`, `license_bundle.py`; `dev/` holds the oracles that made test fixtures. |

## What must stay true

* `PlumDocument` is the only authoritative state. The app changes it through the undo
  history (`apply_op`, or `apply_op_then` for edits that can be large). One gesture is
  one undo step, and undo stores patches, never a snapshot.
* An operation is whole or it did not happen. Cancelling, a user's limit or missing
  memory leaves the document, the selection and the history as they were.
* No operation has a note ceiling of its own. Sizes known up front ask for the memory
  first (`memory::try_vec`, `Output`); long work on a worker is watched by
  `jobs::watch_memory`. Optional limits come from Settings and count the logical
  operation. See `docs/LIMITS.md` before adding any constant that caps a count.
* Preview and Apply use the same kernel. A preview never changes the document.
* Note chunks are shared copy-on-write (`Arc`). Playback, views and statistics read
  them; nothing keeps a second copy of the notes, and no frame walks all notes.
* Dense note rendering keeps every note's own colors over the whole visible range
  (`piano_roll/preview_render.rs` and its tests). Preview limits affect drawing only.
* Ticks are `u64`, BPM is an exact decimal. Floats are for screen positions.
* Files are written to a temporary file, flushed, read back and checked, then renamed.
  Imported events that PlumSpirit does not understand are kept.
* Saved tool ids, parameter keys, `.lup`, `.psc`, clipboard and Lua API 0.2 stay
  readable. A tool's result for given settings does not change between versions.
* The audio callback only reads a ring buffer. No note keeps sounding after a stop.
* Keep the window responsive: more than about 100,000 notes of work belongs on a worker.

## Source style

* `cargo fmt --all` sets the layout (`rustfmt.toml`: 120 columns, as few lines as possible). Comments wrap at the
  same width.
* One implementation of each thing. Before writing a helper, look for it: `transform/bulk.rs`, `Output::each_note`,
  `par.rs` and `model/bitset.rs` in the engine; `test_support` for script tests; the helpers at the top of
  `tests/v09_tool_expansion.rs` for tool tests.
* A tool has one kernel. A new function goes into it, switched off by default; no second kernel beside the old one.
* Code that nothing calls is removed. Tests stay: they are what shows that a rewrite changed nothing.
* Work over many notes runs in parts on several threads through `par.rs`. The result must not depend on the number of
  threads (`PLUMSPIRIT_MIDI_THREADS` sets it for tests).

## Commands

    cargo build --release                               # the program
    cargo test --release -p plumspirit_engine --test v15_unlimited     # one suite
    cargo test --release --workspace                    # everything that is not marked ignored
    cargo run --release -p plumspirit_engine --example edit_bench -- --notes 20000001
    cargo run --release -p plumspirit_engine --example edit_bench -- --notes 1000000 tools    # every tool, with fingerprints
    cargo run --release -p plumspirit_engine --example ladder -- --sizes 10000000
    python3 tools/bench.py OLD_TARGET NEW_TARGET --notes 1000000      # two builds side by side
    tools/build_windows_gnu.sh                          # Windows x64 from Linux
    python3 tools/package.py OUT --soundfont GeneralUser-GS.sf2

Linux needs `libasound2-dev` and the usual X11 / Wayland libraries. Windows needs the
Visual Studio C++ build tools. Optimized tests build much faster with
`CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_OPT_LEVEL=1`; never publish
numbers from that profile.

## Checking a change

1. Run the suite of the code you touched, then its callers. Run the whole workspace
   before a release, not after every edit.
2. A bug fix needs a test that fails without it. An optimization needs the same note
   fingerprint before and after (`edit_bench` prints it) and numbers from a release
   build, with the machine named.
3. Large sizes run through the real path. A test of the limit check alone does not show
   that 20,000,001 notes survive.
4. Windows behavior is verified on Windows. A Linux or Wine run is reported as one.

## Handing over

Leave the branch committed, the version and `CHANGELOG.md` true, and say what was not
verified. Text that users see describes PlumSpirit, not how it was made.
