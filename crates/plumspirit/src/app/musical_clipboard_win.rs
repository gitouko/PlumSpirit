//! Eager Win32 clipboard data survives the publisher's process. The system
//! owns the movable block after a successful SetClipboardData.

use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

use super::packing;

type Result<T> = std::result::Result<T, String>;
const BUSY: &str = "Windows clipboard is busy. Try again in a moment.";
const EMPTY: &str = "The Windows clipboard has no PlumSpirit musical data.";
const INVALID: &str = "The Windows clipboard contains damaged PlumSpirit musical data.";

/// CF_UNICODETEXT (the standard text format; a literal so no extra Win32 feature is needed).
const CF_UNICODETEXT: u32 = 13;

/// A movable block holding `bytes`, ready for [`write`] to hand to Windows.
/// Windows sets no size limit of its own; the block needs free memory.
pub(super) fn stage(bytes: &[u8]) -> Result<Memory> {
    // SAFETY: a plain allocation request; a null result is checked.
    let memory = Memory(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) });
    if memory.0.is_null() {
        return Err(format!(
            "There is not enough memory to put {} on the Windows clipboard.",
            crate::diagnostics::format_bytes(bytes.len() as u64)
        ));
    }
    let lock = Lock::new(memory.0)?;
    // SAFETY: the blocks are distinct and both contain at least bytes.len() bytes.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), lock.ptr, bytes.len()) };
    drop(lock);
    Ok(memory)
}

/// A text block (NUL-terminated UTF-16) for `text`, or null.
fn text_block(text: &str) -> HGLOBAL {
    let utf16 = super::paste_shortcut_text_utf16(text);
    let bytes = utf16.len() * 2;
    // SAFETY: allocation of the bounded text size.
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
    if memory.is_null() {
        return null_mut();
    }
    let Ok(lock) = Lock::new(memory) else {
        // SAFETY: the block was never handed to Windows.
        unsafe { GlobalFree(memory) };
        return null_mut();
    };
    // SAFETY: the block holds at least `bytes` bytes; the source is `bytes` long.
    unsafe { std::ptr::copy_nonoverlapping(utf16.as_ptr().cast::<u8>(), lock.ptr, bytes) };
    drop(lock);
    memory
}

fn format() -> u32 {
    static FORMAT: OnceLock<u32> = OnceLock::new();
    *FORMAT.get_or_init(|| {
        let name: Vec<u16> = "PlumSpirit.MusicalClipboard.v1\0".encode_utf16().collect();
        // SAFETY: name is a live NUL-terminated UTF-16 string.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    })
}

pub(super) fn available() -> bool {
    let format = format();
    // SAFETY: the only argument is a registered clipboard format number.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) != 0 }
}

struct Open;

impl Open {
    fn new(owner: HWND) -> Result<Self> {
        for attempt in 0..4 {
            // SAFETY: owner is NULL for a read, or a live window on this thread.
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            if attempt < 3 {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        Err(BUSY.into())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard through this guard.
        unsafe { CloseClipboard() };
    }
}

struct Owner(HWND);

impl Owner {
    fn new() -> Result<Self> {
        let class = [b'S' as u16, b'T' as u16, b'A' as u16, b'T' as u16, b'I' as u16, b'C' as u16, 0];
        // SAFETY: STATIC is a predefined Windows class. The message-only window
        // has no children or application-owned state and is destroyed on this thread.
        let hwnd = unsafe {
            CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), null_mut(), null())
        };
        if hwnd.is_null() { Err("Could not open a Windows clipboard owner window.".into()) } else { Ok(Self(hwnd)) }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: this guard owns the message-only window on the creating thread.
        unsafe { DestroyWindow(self.0) };
    }
}

/// A global block this process still owns.
pub(in crate::app) struct Memory(HGLOBAL);

// SAFETY: a global memory handle belongs to the process, not to a thread; the
// only access is through GlobalLock, and the owner is unique.
unsafe impl Send for Memory {}

impl Memory {
    /// Windows owns the block now.
    fn given(mut self) {
        self.0 = null_mut();
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: only blocks whose ownership has not transferred are freed here.
            unsafe { GlobalFree(self.0) };
        }
    }
}

struct Lock {
    handle: HGLOBAL,
    ptr: *mut u8,
}

impl Lock {
    fn new(handle: HGLOBAL) -> Result<Self> {
        // SAFETY: callers obtained handle from the clipboard or GlobalAlloc.
        let ptr = unsafe { GlobalLock(handle) }.cast::<u8>();
        if ptr.is_null() {
            return Err("Could not lock the Windows clipboard data.".into());
        }
        Ok(Self { handle, ptr })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: there was a successful GlobalLock on this handle.
        unsafe { GlobalUnlock(self.handle) };
    }
}

pub(super) fn sequence() -> u32 {
    // SAFETY: this is a read-only system clipboard sequence query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Publishes `music`, a text line and other programs' formats. The clipboard
/// keeps its former content unless it could be opened and emptied.
pub(super) fn write(music: Memory, text: &str, extras: Vec<(super::Foreign, Memory)>) -> Result<u32> {
    let format = format();
    if format == 0 {
        return Err("Could not register the PlumSpirit clipboard format.".into());
    }
    let owner = Owner::new()?;
    let _open = Open::new(owner.0)?;
    // SAFETY: the clipboard is open with a non-NULL HWND.
    if unsafe { EmptyClipboard() } == 0 {
        return Err("Windows could not clear the clipboard. Try copying again.".into());
    }
    // SAFETY: as above; the unlocked, moveable HGLOBAL is transferred to Windows only on success.
    if unsafe { SetClipboardData(format, music.0) }.is_null() {
        return Err(format!(
            "Windows could not take the copied music ({}). The clipboard is empty now; try copying again.",
            std::io::Error::last_os_error()
        ));
    }
    music.given();
    // V11-CB-01: a plain-text line beside the payload. Ctrl+V reaches an egui program only as a Paste event, which
    // egui-winit sends only when the clipboard holds text; without it the paste shortcut was silently lost after a
    // PlumSpirit copy (this process or another one).
    let t = text_block(text);
    if !t.is_null() {
        // SAFETY: the clipboard is still open; Windows owns `t` on success.
        if unsafe { SetClipboardData(CF_UNICODETEXT, t) }.is_null() {
            // SAFETY: not transferred: still ours to free.
            unsafe { GlobalFree(t) };
        }
    }
    // v1.4 (S44, S45): Spiderweb Notes and Domino's own format beside the
    // payload, best effort (the PlumSpirit copy has already succeeded).
    for (foreign, block) in extras {
        let format = foreign_format(foreign);
        // SAFETY: the clipboard is still open; Windows owns the block on success.
        if format != 0 && !unsafe { SetClipboardData(format, block.0) }.is_null() {
            block.given();
        }
    }
    Ok(sequence())
}

pub(super) fn read() -> Result<(u32, Vec<u8>)> {
    let format = format();
    if format == 0 {
        return Err(EMPTY.into());
    }
    let _open = Open::new(null_mut())?;
    // SAFETY: the clipboard is open, and Windows holds this handle until close.
    let handle = unsafe { GetClipboardData(format) };
    if handle.is_null() {
        return Err(EMPTY.into());
    }
    // SAFETY: GlobalSize returns zero for invalid handles.
    let size = unsafe { GlobalSize(handle) };
    let lock = Lock::new(handle)?;
    // GlobalAlloc can round up. The header determines the exact encoded length.
    // SAFETY: the locked block has at least `size` bytes.
    let header = unsafe { std::slice::from_raw_parts(lock.ptr, size.min(packing::PEEK)) };
    let len = packing::declared_size(header, size as u64).and_then(|n| usize::try_from(n).ok()).ok_or(INVALID)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| "There is not enough memory to read the musical clipboard.")?;
    // SAFETY: len is checked against GlobalSize and the block is still locked.
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(lock.ptr, len) });
    Ok((sequence(), bytes))
}

/// v1.4 (parity S44, S45): the registered clipboard formats of other programs — "Spiderweb Notes" (`interop::spwnotes`)
/// and Domino's "MidiPortalSequence" (`interop::domino_clip`); protocol names kept exactly.
fn foreign_format(foreign: super::Foreign) -> u32 {
    static FORMATS: [OnceLock<u32>; 2] = [OnceLock::new(), OnceLock::new()];
    *FORMATS[foreign as usize].get_or_init(|| {
        let name: Vec<u16> = format!("{}\0", foreign.format_name()).encode_utf16().collect();
        // SAFETY: name is a live NUL-terminated UTF-16 string.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    })
}

pub(super) fn foreign_available(foreign: super::Foreign) -> bool {
    let format = foreign_format(foreign);
    // SAFETY: the only argument is a registered clipboard format number.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) != 0 }
}

/// The bytes of `foreign`'s format on the clipboard (the readers stop at their data's own end).
pub(super) fn read_foreign(foreign: super::Foreign) -> Result<Vec<u8>> {
    let format = foreign_format(foreign);
    let what = foreign.label();
    if format == 0 {
        return Err(format!("The Windows clipboard has no {what}."));
    }
    let _open = Open::new(null_mut())?;
    // SAFETY: the clipboard is open, and Windows holds this handle until close.
    let handle = unsafe { GetClipboardData(format) };
    if handle.is_null() {
        return Err(format!("The Windows clipboard has no {what}."));
    }
    // SAFETY: GlobalSize returns zero for invalid handles.
    let size = unsafe { GlobalSize(handle) };
    let lock = Lock::new(handle)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| format!("There is not enough memory to read the {what}."))?;
    // SAFETY: size is GlobalSize of the locked block.
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(lock.ptr, size) });
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumspirit_engine::editor::interchange::{self, Music, Origin};
    use plumspirit_engine::editor::{Clipboard, EditControl};
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

    fn note(i: u64) -> NoteRecord {
        let (key, vel) = ((i % 128) as u8, (i % 127) as u8 + 1);
        let attrs = NoteAttrs::new(key, vel, (i % 16) as u8, 64, NoteOffKind::NoteOff);
        NoteRecord::new(i / 128 * 3, 5 + i % 7, attrs.unwrap())
    }

    /// v1.5: a copy past the ceilings of v1.4.2 leaves this process through the real clipboard and is read, whole, by
    /// another one. `PLUMSPIRIT_CLIPBOARD_NOTES` sets its size (default 4,500,000).
    #[test]
    #[ignore = "replaces the content of the Windows clipboard"]
    fn a_large_copy_crosses_processes_through_the_windows_clipboard() {
        const READER: &str = "PLUMSPIRIT_CLIPBOARD_READER";
        const NAME: &str = "a_large_copy_crosses_processes_through_the_windows_clipboard";
        let notes = std::env::var("PLUMSPIRIT_CLIPBOARD_NOTES").ok();
        let n: u64 = notes.map_or(4_500_000, |v| v.parse().unwrap());
        if std::env::var_os(READER).is_some() {
            assert!(available());
            let (_, bytes) = read().unwrap();
            let (_, music) = interchange::decode(&packing::unpack(bytes).unwrap()).unwrap();
            let Music::Notes(clip) = music else { panic!("not notes") };
            assert_eq!(clip.len() as u64, n);
            assert!(clip.records().iter().copied().eq((0..n).map(note)));
            return;
        }
        let mut doc = PlumDocument::new_project("Copy".into(), Bpm::DEFAULT, 480);
        let records: Vec<_> = (0..n).map(note).collect();
        let store = &mut doc.track_mut(0).unwrap().notes;
        store.insert_sorted_batch(&records, true).unwrap();
        let clip = Clipboard::copy_selected(doc.track(0).unwrap()).unwrap();
        let music = Music::Notes(clip.unwrap());
        let origin = Origin::new(&doc, 0);
        let bytes = packing::pack(origin, &music, EditControl::default(), None).unwrap();
        println!("{n} notes, {} bytes on the clipboard", bytes.len());
        write(stage(&bytes).unwrap(), "PlumSpirit", Vec::new()).unwrap();
        drop((doc, records, music, bytes));
        let other = std::process::Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--ignored", "--nocapture"])
            .env(READER, "1")
            .status()
            .unwrap();
        assert!(other.success(), "the other process read something else");
    }
}
