//! Compression of the native clipboard payload (docs/MUSICAL_CLIPBOARD.md).
//!
//! Compressing takes several times as long as everything else a copy does, so
//! it is kept for payloads that would take up a large part of the free memory;
//! it is used when it saves an eighth.
//! `PLUMZLIB` has two 32-bit lengths and is what PlumSpirit up to v1.4.2 reads (up
//! to 64 MiB unpacked); larger payloads use `PLUMZL64`, the same with 64-bit
//! lengths.

use plumspirit_engine::editor::EditControl;
use plumspirit_engine::editor::interchange::{
    self, DECLARED_HEADER, Layout, Music, Origin, declared_len, encode_measured, encode_to,
};
use std::io::{self, Write};

const PACKED: &[u8; 8] = b"PLUMZLIB";
const PACKED_LARGE: &[u8; 8] = b"PLUMZL64";
const HEADER: usize = 16;
const HEADER_LARGE: usize = 24;
/// The largest unpacked payload v1.4.2 and older accept.
const COMPAT_BYTES: u64 = 64 * 1024 * 1024;
/// Payloads up to this part of the free memory are not compressed.
const FREE_PART: u64 = 8;
/// Deflate cannot make data more than 1,032 times smaller, so a header claiming more is damaged or hostile.
const MOST_RATIO: u64 = 1_032;
const INVALID: &str = "Invalid or damaged compressed musical clipboard.";
const MEMORY: &str = "There is not enough memory to unpack the clipboard.";

/// Leading bytes [`declared_size`] needs (or the whole block when shorter).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const PEEK: usize = DECLARED_HEADER;

/// (header length, unpacked size, packed size) of a compressed payload.
fn packed_header(header: &[u8]) -> Option<(usize, u64, u64)> {
    let short = |at: usize| {
        let b = header.get(at..at + 4)?;
        Some(u64::from(u32::from_le_bytes(b.try_into().ok()?)))
    };
    let long = |at: usize| {
        let b = header.get(at..at + 8)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    };
    match header.get(..8)? {
        m if m == PACKED => Some((HEADER, short(8)?, short(12)?)),
        m if m == PACKED_LARGE => Some((HEADER_LARGE, long(8)?, long(16)?)),
        _ => None,
    }
}

/// The exact payload size its header declares, for a clipboard block of
/// `allocated` bytes (the system may round a block up).
pub(super) fn declared_size(header: &[u8], allocated: u64) -> Option<u64> {
    match packed_header(header) {
        Some((head, _, size)) => (head as u64 + 1..=allocated).contains(&size).then_some(size),
        None => declared_len(header, allocated),
    }
}

/// A growing buffer that refuses to pass `limit` bytes.
struct BoundedBytes {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for BoundedBytes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if (self.bytes.len() + buf.len()) as u64 > self.limit {
            return Err(io::Error::other("compression saves too little space"));
        }
        self.bytes.try_reserve(buf.len()).map_err(io::Error::other)?;
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The clipboard payload of `music`. `limit` is the user's payload limit (unpacked bytes), if one is on.
pub(super) fn pack(
    origin: Origin, music: &Music, control: EditControl<'_>, limit: Option<u64>,
) -> Result<Vec<u8>, String> {
    let layout = interchange::layout(origin, music, control)?;
    let size = layout.bytes();
    check_size(size, limit)?;
    let free = crate::platform::available_memory_bytes();
    if free.is_none_or(|free| size <= free / FREE_PART) {
        return encode_measured(layout, origin, music, control);
    }
    compressed(layout, origin, music, control)
}

/// [`pack`] with little memory left: the payload is compressed while it is
/// written, so its uncompressed form never exists in memory.
fn compressed(layout: Layout, origin: Origin, music: &Music, control: EditControl<'_>) -> Result<Vec<u8>, String> {
    let size = layout.bytes();
    let large = size > COMPAT_BYTES;
    let header = if large { HEADER_LARGE } else { HEADER };
    let mut out = BoundedBytes { bytes: vec![0; header], limit: size / 8 * 7 };
    let mut encoder = flate2::write::ZlibEncoder::new(&mut out, flate2::Compression::fast());
    let written = encode_to(layout, origin, music, control, &mut encoder)
        .and_then(|()| encoder.finish().map(drop).map_err(|e| e.to_string()));
    if let Err(e) = written {
        // A cancelled copy ends here; one that hardly shrinks is sent as it is.
        control.tick(0).map_err(|c| c.user_message())?;
        log::debug!("musical clipboard sent uncompressed: {e}");
        drop(out);
        return encode_measured(layout, origin, music, control);
    }
    let mut bytes = out.bytes;
    let packed = bytes.len() as u64;
    if large {
        bytes[..8].copy_from_slice(PACKED_LARGE);
        bytes[8..16].copy_from_slice(&size.to_le_bytes());
        bytes[16..24].copy_from_slice(&packed.to_le_bytes());
    } else {
        bytes[..8].copy_from_slice(PACKED);
        bytes[8..12].copy_from_slice(&(size as u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&(packed as u32).to_le_bytes());
    }
    Ok(bytes)
}

/// Refuses a payload above the user's `limit` (unpacked bytes).
fn check_size(size: u64, limit: Option<u64>) -> Result<(), String> {
    match limit.filter(|&l| size > l) {
        Some(limit) => Err(super::over_limit(
            "payload size",
            &crate::diagnostics::format_bytes(size),
            &crate::diagnostics::format_bytes(limit),
        )),
        None => Ok(()),
    }
}

/// [`check_size`] for a payload read from the clipboard, before it is unpacked.
pub(super) fn check_packed(bytes: &[u8], limit: Option<u64>) -> Result<(), String> {
    let size = packed_header(bytes).map_or(bytes.len() as u64, |(_, size, _)| size);
    check_size(size, limit)
}

/// The wire payload inside `bytes`. Memory is taken as data really arrives, never on the word of the header.
pub(super) fn unpack(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if declared_size(&bytes, bytes.len() as u64) != Some(bytes.len() as u64) {
        return Err(INVALID.into());
    }
    let Some((head, size, _)) = packed_header(&bytes) else {
        return Ok(bytes);
    };
    let compressed = &bytes[head..];
    if size > (compressed.len() as u64).saturating_mul(MOST_RATIO) {
        return Err(INVALID.into());
    }
    let size = usize::try_from(size).map_err(|_| MEMORY)?;
    let mut out: Vec<u8> = Vec::new();
    let mut decoder = flate2::Decompress::new(true);
    loop {
        if out.len() == out.capacity() {
            // One byte past the declared size shows data that is too long.
            let room = (size + 1 - out.len()).min(out.len().max(4 << 20));
            out.try_reserve_exact(room).map_err(|_| MEMORY)?;
        }
        let used = decoder.total_in() as usize;
        let had = out.len();
        let status = decoder
            .decompress_vec(&compressed[used..], &mut out, flate2::FlushDecompress::None)
            .map_err(|_| INVALID)?;
        if out.len() > size {
            return Err(INVALID.into());
        }
        if status == flate2::Status::StreamEnd {
            break;
        }
        if out.len() == had && decoder.total_in() as usize == used {
            return Err(INVALID.into());
        }
    }
    if out.len() != size || decoder.total_in() != compressed.len() as u64 {
        return Err(INVALID.into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumspirit_engine::editor::Clipboard;
    use plumspirit_engine::editor::interchange::encode_controlled;
    use plumspirit_engine::model::project::KeyRange;
    use plumspirit_engine::model::{Division, NoteAttrs, NoteRecord};

    const ORIGIN: Origin = Origin { division: Division::ppqn(960), keys: KeyRange::Standard, anchor: 0 };

    fn music(notes: u64) -> Music {
        let a = NoteAttrs::default_for_pitch(60).unwrap();
        Music::Notes(Clipboard::from_channel_records((0..notes).map(|i| NoteRecord::new(i * 3, 2, a)).collect()))
    }

    fn packed(notes: u64) -> Vec<u8> {
        let (music, control) = (music(notes), EditControl::default());
        let layout = interchange::layout(ORIGIN, &music, control).unwrap();
        compressed(layout, ORIGIN, &music, control).unwrap()
    }

    #[test]
    fn the_wrapper_round_trips_and_keeps_the_compatible_form_while_it_fits() {
        let small = pack(ORIGIN, &music(10), EditControl::default(), None).unwrap();
        assert_eq!(&small[..8], b"PLUMCLIP");
        assert_eq!(unpack(small.clone()).unwrap(), small);
        let wire = encode_controlled(ORIGIN, &music(100_000), EditControl::default()).unwrap();
        let p = packed(100_000);
        assert_eq!(&p[..8], PACKED);
        assert!(p.len() < wire.len() / 10);
        assert_eq!(unpack(p).unwrap(), wire);
    }

    #[test]
    fn damaged_wrappers_are_refused() {
        let good = packed(100_000);
        let size = u32::from_le_bytes(good[8..12].try_into().unwrap());
        for len in [33, size - 1, size + 1, u32::MAX] {
            let mut bad = good.clone();
            bad[8..12].copy_from_slice(&len.to_le_bytes());
            assert!(unpack(bad).is_err(), "{len}");
        }
        for cut in [0, 7, 15, 16, 17, good.len() / 2, good.len() - 1] {
            assert!(unpack(good[..cut].to_vec()).is_err(), "{cut}");
        }
        let mut extra = good.clone();
        extra.push(0);
        let len = extra.len() as u32;
        extra[12..16].copy_from_slice(&len.to_le_bytes());
        assert!(unpack(extra).is_err());
        // A 64-bit header may not promise more than deflate can hold.
        let mut huge = PACKED_LARGE.to_vec();
        huge.extend_from_slice(&(1u64 << 50).to_le_bytes());
        huge.extend_from_slice(&(good.len() as u64 + 8).to_le_bytes());
        huge.extend_from_slice(&good[HEADER..]);
        assert_eq!(unpack(huge).unwrap_err(), INVALID);
    }

    #[test]
    fn a_payload_limit_refuses_before_packing() {
        let r = pack(ORIGIN, &music(100_000), EditControl::default(), Some(1000));
        assert!(r.unwrap_err().contains("payload size"));
        assert!(pack(ORIGIN, &music(10), EditControl::default(), Some(1000)).is_ok());
    }
}
