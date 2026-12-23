# PlumSpirit v1.5.0

PlumSpirit is a community-based Black MIDI editor for Windows x64. It edits
MIDI and native projects, visualizes dense note arrangements and provides
tools for note transformations, mathematical artwork and Lua extensions.

Extract the Windows ZIP and open **PlumSpirit.exe**. Open a MIDI or native
project from the File menu. Use the Piano Roll to select and edit notes.
Press **F1** for the built-in guide and **F2** for Note Properties.

Editing, copying and pasting have no fixed note, size or duration limit in
this version; what fits in memory works, and an edit that does not fit leaves
the project unchanged. **Settings → Performance / Memory** offers optional
limits, all off by default. See the [changelog](CHANGELOG.md) for details.

## Source build

The Windows release candidate uses Rust 1.97 with the MSVC x64 tools and the
Windows SDK. From the source directory in PowerShell:

    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --locked --release -p plumspirit --bin PlumSpirit --target x86_64-pc-windows-msvc

The output is in `target/x86_64-pc-windows-msvc/release/`. On Linux,
`tools/build_windows_gnu.sh` builds the same program with mingw-w64. Use
`cargo test --locked --workspace` for automated verification. The
[Lua API reference](docs/LUA_API.md) and the bundled examples are available
to plugin authors.

The owner has chosen no license for PlumSpirit. The source is supplied for
inspection. Third-party components retain their own notices and licenses.
