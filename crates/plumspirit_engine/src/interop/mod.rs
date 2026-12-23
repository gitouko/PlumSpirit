//! Read-only decoders for foreign sequencer projects (PlumSpirit v1.1, V11-FMT-01 / V11-FMT-02): FL Studio `.flp`
//! ([`flp`]) and Domino `.dms` ([`dms`]).
//!
//! These modules are the *source* layer of the importer: they walk the bytes of a file with explicit bounds and hand
//! every record to a visitor, in file order, without building the whole project in memory. High-cardinality data (FL
//! pattern notes, Domino note containers) is streamed record by record; only small metadata payloads are ever buffered,
//! and each buffer is capped by [`DecodeLimits`]. Turning these records into a PlumSpirit document (tracks, Clips,
//! Patterns, an import report) is a separate layer (V11-FMT-03).
//!
//! What the field layouts mean, how they were verified and what is still unknown
//! is recorded in `docs/v1_1/FORMAT_EVIDENCE.md`; the decoders do not interpret
//! fields whose meaning has not been verified, they pass them through raw.
//!
//! Formats are detected by content ([`detect`]), never by file extension. Nothing
//! here writes to the source file or executes anything it contains.

pub mod dms;
pub mod dms_write;
pub mod domino_clip;
pub mod flp;
pub mod flp_auto;
pub mod import;
pub mod inflate;
pub mod spwb;
pub mod spwnotes;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

/// A foreign project format recognised by its leading bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFormat {
    /// FL Studio project: `FLhd` header chunk.
    FlStudio,
    /// Domino project: `PortalSequenceData` then a zlib stream.
    Domino,
    /// v1.4 (parity S42): Spiderweb project, `.spwb` (gzip JSON) or an older plain `.json` (recognised with its file
    /// name: see [`import::detect_path`]).
    Spiderweb,
}

/// Identifies a supported foreign project from its first bytes (at least 18 are
/// needed to recognise Domino). Extensions are deliberately not consulted.
pub fn detect(head: &[u8]) -> Option<SourceFormat> {
    if head.starts_with(flp::MAGIC_HEADER) {
        Some(SourceFormat::FlStudio)
    } else if head.starts_with(dms::MAGIC) {
        Some(SourceFormat::Domino)
    } else {
        None
    }
}

/// Resource bounds for one decode. Defaults are generous for real Black MIDI projects (the supplied FLP has 7.5 M note
/// records, the DMS 10.3 M notes and 413 MB of inflated chunks) but finite, so malformed or hostile files fail cleanly
/// instead of exhausting memory or time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    /// Most bytes a compressed stream may expand to (DMS), checked before the declared size is trusted for anything.
    pub max_inflated_bytes: u64,
    /// Largest single payload held in memory (names, properties, small blobs).
    /// Larger payloads are streamed (notes) or reported by length and CRC.
    pub max_buffered_payload: usize,
    /// Largest Domino event container (a note is 34 bytes).
    pub max_event_container: usize,
    /// Most records (events, notes, chunks) one file may contain.
    pub max_records: u64,
    /// Most tracks / channels / patterns a file may declare.
    pub max_tracks: u32,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        DecodeLimits {
            max_inflated_bytes: 4 << 30,
            max_buffered_payload: 16 << 20,
            max_event_container: 64 << 10,
            max_records: 1 << 32,
            max_tracks: 65_536,
        }
    }
}

/// Why a decode stopped. `offset` is a byte offset in the file (FLP) or in the
/// inflated chunk stream (DMS), as stated by `in_inflated`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    pub kind: DecodeErrorKind,
    pub offset: u64,
    pub in_inflated: bool,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeErrorKind {
    /// The leading bytes are not this format.
    NotThisFormat,
    /// The file ends inside a structure.
    Truncated,
    /// A length, count or field contradicts the format.
    Malformed,
    /// A [`DecodeLimits`] bound would be exceeded.
    LimitExceeded,
    /// The system is out of memory for this project.
    OutOfMemory,
    /// The caller's cancel flag was set.
    Cancelled,
    /// Reading the source failed.
    Io,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (at byte {}{})",
            self.message.trim_end_matches('.'),
            self.offset,
            if self.in_inflated { " of the decompressed data" } else { "" }
        )?;
        f.write_str(".")
    }
}

impl std::error::Error for DecodeError {}

impl DecodeError {
    pub(crate) fn new(kind: DecodeErrorKind, offset: u64, message: impl Into<String>) -> Self {
        DecodeError { kind, offset, in_inflated: false, message: message.into() }
    }

    pub(crate) fn from_io(e: std::io::Error, offset: u64) -> Self {
        let kind = match e.kind() {
            std::io::ErrorKind::UnexpectedEof => DecodeErrorKind::Truncated,
            std::io::ErrorKind::InvalidData => DecodeErrorKind::Malformed,
            _ => DecodeErrorKind::Io,
        };
        let mut message = e.to_string();
        if !message.ends_with('.') {
            message.push('.');
        }
        DecodeError::new(kind, offset, message)
    }
}

/// Optional cooperative cancellation, polled every few thousand records.
#[derive(Clone, Copy, Default)]
pub struct Cancel<'a>(pub Option<&'a AtomicBool>);

impl Cancel<'_> {
    #[inline]
    pub(crate) fn check(&self, offset: u64) -> Result<(), DecodeError> {
        match self.0 {
            Some(flag) if flag.load(Ordering::Relaxed) => {
                Err(DecodeError::new(DecodeErrorKind::Cancelled, offset, "The import was canceled."))
            }
            _ => Ok(()),
        }
    }
}

/// A bounded pull buffer over a byte source with an exact running offset.
pub(crate) struct Pull<R: std::io::Read> {
    src: R,
    buf: Vec<u8>,
    start: usize,
    end: usize,
    /// Offset of `buf[start]` in the source.
    offset: u64,
    eof: bool,
}

impl<R: std::io::Read> Pull<R> {
    pub(crate) fn new(src: R, capacity: usize) -> Self {
        Pull { src, buf: vec![0; capacity.max(64)], start: 0, end: 0, offset: 0, eof: false }
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    /// Makes `n` bytes available (n must fit the buffer) and returns them without
    /// consuming. Fewer than `n` only at end of input.
    pub(crate) fn peek(&mut self, n: usize) -> Result<&[u8], DecodeError> {
        debug_assert!(n <= self.buf.len());
        if self.end - self.start < n {
            if self.start + n > self.buf.len() {
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            while self.end - self.start < n && !self.eof {
                match self.src.read(&mut self.buf[self.end..]) {
                    Ok(0) => self.eof = true,
                    Ok(k) => self.end += k,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(DecodeError::from_io(e, self.offset)),
                }
            }
        }
        let have = (self.end - self.start).min(n);
        Ok(&self.buf[self.start..self.start + have])
    }

    /// Consumes exactly `n` bytes (n must fit the buffer).
    pub(crate) fn take(&mut self, n: usize) -> Result<&[u8], DecodeError> {
        let off = self.offset;
        if self.peek(n)?.len() < n {
            return Err(DecodeError::new(DecodeErrorKind::Truncated, off, "The file ends inside a record."));
        }
        let s = self.start;
        self.start += n;
        self.offset += n as u64;
        Ok(&self.buf[s..s + n])
    }

    /// True when no byte is left.
    pub(crate) fn at_end(&mut self) -> Result<bool, DecodeError> {
        Ok(self.peek(1)?.is_empty())
    }

    pub(crate) fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Consumes `n` bytes of any size in buffer-sized pieces, handing each to `f`.
    pub(crate) fn stream(&mut self, mut n: u64, mut f: impl FnMut(&[u8])) -> Result<(), DecodeError> {
        let cap = self.buf.len();
        while n > 0 {
            let k = n.min(cap as u64) as usize;
            let piece = self.take(k)?;
            f(piece);
            n -= k as u64;
        }
        Ok(())
    }

    pub(crate) fn into_inner(self) -> R {
        self.src
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_detected_by_content_not_by_extension() {
        assert_eq!(detect(b"FLhd\x06\0\0\0"), Some(SourceFormat::FlStudio));
        assert_eq!(detect(b"PortalSequenceData\0\0\0\0x\x9c"), Some(SourceFormat::Domino));
        assert_eq!(detect(b"MThd\0\0\0\x06"), None);
        assert_eq!(detect(b"Portal"), None);
        assert_eq!(detect(b""), None);
    }

    #[test]
    fn decode_errors_read_as_one_sentence() {
        let mut e = DecodeError::new(DecodeErrorKind::Malformed, 12, "A length is wrong.");
        assert_eq!(e.to_string(), "A length is wrong (at byte 12).");
        e.in_inflated = true;
        assert_eq!(e.to_string(), "A length is wrong (at byte 12 of the decompressed data).");
    }
}
