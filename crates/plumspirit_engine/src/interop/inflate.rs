//! A bounded, streaming zlib (RFC 1950 / 1951) decoder (V11-FMT-02).
//!
//! [`ZlibReader`] implements [`std::io::Read`] over a compressed source and never holds more than a fixed window of
//! decompressed data (32 KiB of history plus one output slice), so a 18 MB Domino `.dms` file that expands to ~413 MB
//! is decoded in constant memory. The engine's whole-buffer `codec::zlib_decompress` (used by `.lup` sections and
//! history) is left unchanged.
//!
//! Every length, distance and table is validated; malformed input returns an [`std::io::Error`] of kind `InvalidData`
//! (never a panic), truncated input returns `UnexpectedEof`, and output beyond `limit` bytes is refused before it is
//! produced. The Adler-32 trailer is checked when the stream ends, and the number of compressed bytes consumed is exact
//! (see [`ZlibReader::consumed`]) so callers can reject trailing data.

use std::io::{self, Read};

const HISTORY: usize = 32 * 1024;
const SLICE: usize = 256 * 1024;
const FAST_BITS: u32 = 10;
const MAX_MATCH: usize = 258;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// A canonical Huffman table with a `FAST_BITS` direct lookup and a canonical slow path for longer codes.
struct Table {
    /// (symbol << 4) | length for codes up to FAST_BITS bits; 0 = use slow path.
    fast: Vec<u16>,
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Table {
    fn new(lengths: &[u8]) -> Result<Table, io::Error> {
        let mut count = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err(bad("A Huffman code length is longer than 15 bits."));
            }
            count[usize::from(l)] += 1;
        }
        count[0] = 0;
        let mut left: i32 = 1;
        for &c in &count[1..] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(bad("A Huffman table is over-subscribed."));
            }
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[usize::from(offs[usize::from(l)])] = s as u16;
                offs[usize::from(l)] += 1;
            }
        }
        // Direct table: assign canonical codes, store them bit-reversed.
        let mut fast = vec![0u16; 1 << FAST_BITS];
        let mut next = [0u32; 16];
        let mut c = 0u32;
        for len in 1..16usize {
            next[len] = c;
            c = (c + u32::from(count[len])) << 1;
        }
        for (s, &l) in lengths.iter().enumerate() {
            let l = u32::from(l);
            if l == 0 {
                continue;
            }
            let code = next[l as usize];
            next[l as usize] += 1;
            if l <= FAST_BITS {
                let mut rev = 0u32;
                for i in 0..l {
                    rev |= ((code >> i) & 1) << (l - 1 - i);
                }
                let entry = ((s as u16) << 4) | l as u16;
                let mut k = rev;
                while k < (1 << FAST_BITS) {
                    fast[k as usize] = entry;
                    k += 1 << l;
                }
            }
        }
        Ok(Table { fast, count, symbol })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    /// Between blocks: read the next block header.
    Header,
    /// Inside a stored block with this many bytes left.
    Stored(usize),
    /// Inside a Huffman block (tables in `lit` / `dist`).
    Huffman,
    /// After the final block's end code and the checked Adler-32 trailer.
    Done,
}

/// LSB-first bit input over a byte source.
struct BitIn<R: Read> {
    src: R,
    inbuf: Box<[u8]>,
    in_pos: usize,
    in_len: usize,
    src_eof: bool,
    /// Compressed bytes taken from `src` into `inbuf` so far.
    fetched: u64,
    bitbuf: u64,
    nbits: u32,
}

/// Streaming zlib decoder over any [`Read`] source. See the module docs.
pub struct ZlibReader<R: Read> {
    inp: BitIn<R>,
    /// Decompressed bytes: `buf[..served]` already returned (the tail of it is the
    /// back-reference history), `buf[served..produced]` waiting to be returned.
    buf: Box<[u8]>,
    served: usize,
    produced: usize,
    total_out: u64,
    limit: u64,
    block: Block,
    last_block: bool,
    lit: Option<Table>,
    dist: Option<Table>,
    adler_a: u32,
    adler_b: u32,
    adler_from: usize,
}

impl<R: Read> ZlibReader<R> {
    /// Starts decoding a zlib stream (2-byte header first) from `src`. Output past `limit` bytes is an error.
    pub fn new(src: R, limit: u64) -> io::Result<ZlibReader<R>> {
        let mut z = ZlibReader {
            inp: BitIn {
                src,
                inbuf: vec![0u8; 64 * 1024].into_boxed_slice(),
                in_pos: 0,
                in_len: 0,
                src_eof: false,
                fetched: 0,
                bitbuf: 0,
                nbits: 0,
            },
            buf: vec![0u8; HISTORY + SLICE + MAX_MATCH].into_boxed_slice(),
            served: 0,
            produced: 0,
            total_out: 0,
            limit,
            block: Block::Header,
            last_block: false,
            lit: None,
            dist: None,
            adler_a: 1,
            adler_b: 0,
            adler_from: 0,
        };
        let cmf = z.inp.bits(8)? as u8;
        let flg = z.inp.bits(8)? as u8;
        if cmf & 0x0f != 8 || cmf >> 4 > 7 || (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 || flg & 0x20 != 0 {
            return Err(bad("The data does not start with a valid zlib header."));
        }
        Ok(z)
    }

    /// Decompressed bytes produced so far.
    pub fn total_out(&self) -> u64 {
        self.total_out
    }

    /// True after the final block and a matching Adler-32 trailer.
    pub fn finished(&self) -> bool {
        self.block == Block::Done
    }

    /// Exact number of compressed bytes consumed (header, blocks and trailer);
    /// only meaningful once [`finished`](Self::finished).
    pub fn consumed(&self) -> u64 {
        let i = &self.inp;
        i.fetched - (i.in_len - i.in_pos) as u64 - u64::from(i.nbits / 8)
    }

    /// Returns the underlying source and any compressed bytes read ahead of the
    /// end of the stream (trailing data), for callers that must reject it.
    pub fn into_parts(self) -> (R, Vec<u8>) {
        let i = self.inp;
        let mut rest = Vec::new();
        let mut bits = i.bitbuf;
        for _ in 0..i.nbits / 8 {
            rest.push(bits as u8);
            bits >>= 8;
        }
        rest.extend_from_slice(&i.inbuf[i.in_pos..i.in_len]);
        (i.src, rest)
    }
}

impl<R: Read> BitIn<R> {
    fn fill_input(&mut self) -> io::Result<bool> {
        if self.src_eof {
            return Ok(false);
        }
        loop {
            match self.src.read(&mut self.inbuf) {
                Ok(0) => {
                    self.src_eof = true;
                    return Ok(false);
                }
                Ok(n) => {
                    self.in_pos = 0;
                    self.in_len = n;
                    self.fetched += n as u64;
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Tops the bit buffer up to at least 56 bits where input remains.
    #[inline]
    fn refill(&mut self) -> io::Result<()> {
        while self.nbits <= 56 {
            if self.in_pos == self.in_len && !self.fill_input()? {
                return Ok(());
            }
            self.bitbuf |= u64::from(self.inbuf[self.in_pos]) << self.nbits;
            self.in_pos += 1;
            self.nbits += 8;
        }
        Ok(())
    }

    #[inline]
    fn bits(&mut self, n: u32) -> io::Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        if self.nbits < n {
            self.refill()?;
            if self.nbits < n {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "The compressed data ends in the middle of the stream.",
                ));
            }
        }
        let v = (self.bitbuf & ((1u64 << n) - 1)) as u32;
        self.bitbuf >>= n;
        self.nbits -= n;
        Ok(v)
    }

    #[inline]
    fn decode(&mut self, t: &Table) -> io::Result<u16> {
        if self.nbits < 15 {
            self.refill()?;
        }
        let e = t.fast[(self.bitbuf & ((1 << FAST_BITS) - 1)) as usize];
        if e != 0 {
            let len = u32::from(e & 15);
            if len > self.nbits {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "The compressed data ends in the middle of the stream.",
                ));
            }
            self.bitbuf >>= len;
            self.nbits -= len;
            return Ok(e >> 4);
        }
        // Canonical slow path (codes longer than FAST_BITS, or invalid codes).
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        let mut bits = self.bitbuf;
        for len in 1..16u32 {
            if len > self.nbits {
                break;
            }
            code |= (bits & 1) as i32;
            bits >>= 1;
            let count = i32::from(t.count[len as usize]);
            if code - count < first {
                let s = t
                    .symbol
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or_else(|| bad("An invalid Huffman code was found."))?;
                self.bitbuf >>= len;
                self.nbits -= len;
                return Ok(s);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(bad("An invalid Huffman code was found."))
    }
}

impl<R: Read> ZlibReader<R> {
    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.inp.bits(8)? as u8)
    }

    fn bits(&mut self, n: u32) -> io::Result<u32> {
        self.inp.bits(n)
    }

    #[inline]
    fn decode(&mut self, which_lit: bool) -> io::Result<u16> {
        let t = if which_lit { self.lit.as_ref() } else { self.dist.as_ref() }
            .ok_or_else(|| bad("A Huffman block has no tables."))?;
        self.inp.decode(t)
    }

    fn read_block_header(&mut self) -> io::Result<()> {
        self.last_block = self.bits(1)? == 1;
        match self.bits(2)? {
            0 => {
                let drop = self.inp.nbits % 8;
                self.bits(drop)?;
                let len = self.bits(16)? as u16;
                let nlen = self.bits(16)? as u16;
                if len != !nlen {
                    return Err(bad("A stored block's length check failed."));
                }
                self.block = Block::Stored(usize::from(len));
            }
            1 => {
                let mut l = [0u8; 288];
                l[..144].fill(8);
                l[144..256].fill(9);
                l[256..280].fill(7);
                l[280..].fill(8);
                self.lit = Some(Table::new(&l)?);
                self.dist = Some(Table::new(&[5u8; 30])?);
                self.block = Block::Huffman;
            }
            2 => {
                let nlen = self.bits(5)? as usize + 257;
                let ndist = self.bits(5)? as usize + 1;
                let ncode = self.bits(4)? as usize + 4;
                if nlen > 286 || ndist > 30 {
                    return Err(bad("A dynamic block declares too many codes."));
                }
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cl = [0u8; 19];
                for &o in &ORDER[..ncode] {
                    cl[o] = self.bits(3)? as u8;
                }
                self.lit = Some(Table::new(&cl)?);
                let mut lens = vec![0u8; nlen + ndist];
                let mut i = 0;
                while i < nlen + ndist {
                    let sym = self.decode(true)?;
                    let (val, rep) = match sym {
                        0..=15 => (sym as u8, 1),
                        16 => {
                            let prev = i
                                .checked_sub(1)
                                .map(|p| lens[p])
                                .ok_or_else(|| bad("A code-length repeat has nothing to repeat."))?;
                            (prev, 3 + self.bits(2)? as usize)
                        }
                        17 => (0, 3 + self.bits(3)? as usize),
                        18 => (0, 11 + self.bits(7)? as usize),
                        _ => return Err(bad("An invalid code-length symbol was found.")),
                    };
                    if i + rep > nlen + ndist {
                        return Err(bad("Code lengths overrun the declared count."));
                    }
                    lens[i..i + rep].fill(val);
                    i += rep;
                }
                if lens[256] == 0 {
                    return Err(bad("A dynamic block has no end-of-block code."));
                }
                self.lit = Some(Table::new(&lens[..nlen])?);
                self.dist = Some(Table::new(&lens[nlen..])?);
                self.block = Block::Huffman;
            }
            _ => return Err(bad("A block uses the reserved type 3.")),
        }
        Ok(())
    }

    /// Moves the history window to the front when the output area is full.
    fn compact(&mut self) {
        // Slide once the output area cannot take a whole match (the decode loop stops at exactly `len - MAX_MATCH`, so
        // `>=`, not `>`: equality used to leave no room and no slide, an endless loop on real Domino data).
        if self.produced < self.buf.len() - MAX_MATCH {
            return;
        }
        self.update_adler();
        let keep_from = self.served.saturating_sub(HISTORY);
        self.buf.copy_within(keep_from..self.produced, 0);
        self.served -= keep_from;
        self.produced -= keep_from;
        self.adler_from -= keep_from;
    }

    fn update_adler(&mut self) {
        let (mut a, mut b) = (self.adler_a, self.adler_b);
        for c in self.buf[self.adler_from..self.produced].chunks(5552) {
            for &x in c {
                a += u32::from(x);
                b += a;
            }
            a %= 65521;
            b %= 65521;
        }
        self.adler_a = a;
        self.adler_b = b;
        self.adler_from = self.produced;
    }

    #[inline]
    fn room(&self, n: usize) -> io::Result<()> {
        if self.total_out + n as u64 > self.limit {
            return Err(bad("The data expands beyond the allowed size."));
        }
        Ok(())
    }

    /// Decodes until at least one byte is waiting or the stream is done.
    fn produce(&mut self) -> io::Result<()> {
        while self.served == self.produced && self.block != Block::Done {
            self.compact();
            let target = self.buf.len() - MAX_MATCH;
            while self.produced < target && self.block != Block::Done {
                match self.block {
                    Block::Header => self.read_block_header()?,
                    Block::Stored(left) => {
                        if left == 0 {
                            self.block = if self.last_block {
                                self.finish()?;
                                Block::Done
                            } else {
                                Block::Header
                            };
                            continue;
                        }
                        let n = left.min(target - self.produced);
                        self.room(n)?;
                        for k in 0..n {
                            self.buf[self.produced + k] = self.byte()?;
                        }
                        self.produced += n;
                        self.total_out += n as u64;
                        self.block = Block::Stored(left - n);
                    }
                    Block::Huffman => {
                        let sym = usize::from(self.decode(true)?);
                        if sym < 256 {
                            self.room(1)?;
                            self.buf[self.produced] = sym as u8;
                            self.produced += 1;
                            self.total_out += 1;
                        } else if sym == 256 {
                            self.block = if self.last_block {
                                self.finish()?;
                                Block::Done
                            } else {
                                Block::Header
                            };
                        } else {
                            let s = sym - 257;
                            if s >= 29 {
                                return Err(bad("An invalid length symbol was found."));
                            }
                            if self.inp.nbits < 48 {
                                self.inp.refill()?;
                            }
                            let len = usize::from(LBASE[s]) + self.bits(u32::from(LEXT[s]))? as usize;
                            let d = usize::from(self.decode(false)?);
                            if d >= 30 {
                                return Err(bad("An invalid distance symbol was found."));
                            }
                            let dist = usize::from(DBASE[d]) + self.bits(u32::from(DEXT[d]))? as usize;
                            if dist as u64 > self.total_out || dist > self.produced {
                                return Err(bad("A back-reference points before the data."));
                            }
                            self.room(len)?;
                            let from = self.produced - dist;
                            if dist >= len {
                                self.buf.copy_within(from..from + len, self.produced);
                            } else {
                                for k in 0..len {
                                    self.buf[self.produced + k] = self.buf[from + k];
                                }
                            }
                            self.produced += len;
                            self.total_out += len as u64;
                        }
                    }
                    Block::Done => {}
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.update_adler();
        let drop = self.inp.nbits % 8;
        self.bits(drop)?;
        let mut v = 0u32;
        for _ in 0..4 {
            v = (v << 8) | u32::from(self.byte()?);
        }
        if v != (self.adler_b << 16) | self.adler_a {
            return Err(bad("The zlib checksum does not match the data."));
        }
        Ok(())
    }
}

impl<R: Read> Read for ZlibReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.produce()?;
        let n = (self.produced - self.served).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.served..self.served + n]);
        self.served += n;
        Ok(n)
    }
}

const LBASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DEXT: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{zlib_compress, zlib_decompress};

    fn inflate_all(data: &[u8], limit: u64) -> io::Result<(Vec<u8>, u64, Vec<u8>)> {
        let mut z = ZlibReader::new(data, limit)?;
        let mut out = Vec::new();
        let mut chunk = [0u8; 777];
        loop {
            let n = z.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
        }
        assert!(z.finished());
        let consumed = z.consumed();
        let (_, rest) = z.into_parts();
        Ok((out, consumed, rest))
    }

    fn sample(n: usize, seed: u64) -> Vec<u8> {
        let mut s = seed;
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            // runs and repetition so matches of every length and distance occur
            let b = if (i / 3000) % 3 == 0 { (s >> 59) as u8 } else { (i % 251) as u8 ^ ((i / 40_000) as u8) };
            v.push(b);
        }
        v
    }

    #[test]
    fn streaming_inflate_equals_the_whole_buffer_decoder_across_window_slides() {
        // 700 kB passes the 32 KiB history + 256 KiB slice window twice.
        for (n, seed) in [(0usize, 1u64), (1, 2), (70_000, 3), (700_000, 4)] {
            let data = sample(n, seed);
            let z = zlib_compress(&data);
            let (out, consumed, rest) = inflate_all(&z, u64::MAX).unwrap();
            assert_eq!(out, data);
            if n <= 70_000 {
                assert_eq!(zlib_decompress(&z, usize::MAX).unwrap(), data);
            }
            assert_eq!(consumed, z.len() as u64);
            assert!(rest.is_empty());
        }
    }

    #[test]
    fn output_that_fills_the_window_exactly_still_slides() {
        // Stored blocks fill the output area to the exact stop point.
        let full = HISTORY + SLICE;
        let data: Vec<u8> = (0..full * 2 + 5).map(|i| (i * 31 % 253) as u8).collect();
        let mut z = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
        for (i, c) in chunks.iter().enumerate() {
            z.push(u8::from(i + 1 == chunks.len()));
            let l = c.len() as u16;
            z.extend_from_slice(&l.to_le_bytes());
            z.extend_from_slice(&(!l).to_le_bytes());
            z.extend_from_slice(c);
        }
        z.extend_from_slice(&crate::codec::adler32(&data).to_be_bytes());
        let (out, consumed, _) = inflate_all(&z, u64::MAX).unwrap();
        assert_eq!(out, data);
        assert_eq!(consumed, z.len() as u64);
    }

    #[test]
    fn stored_blocks_and_trailing_bytes_are_reported_exactly() {
        // zlib header, one final stored block "abc", adler32("abc"), then junk.
        let mut z = vec![0x78, 0x01, 0x01, 3, 0, !3u8, 0xff];
        z.extend_from_slice(b"abc");
        z.extend_from_slice(&crate::codec::adler32(b"abc").to_be_bytes());
        let stream_len = z.len() as u64;
        z.extend_from_slice(b"JUNK");
        let (out, consumed, rest) = inflate_all(&z, 10).unwrap();
        assert_eq!(out, b"abc");
        assert_eq!(consumed, stream_len);
        assert_eq!(rest, b"JUNK");
    }

    #[test]
    fn output_past_the_limit_is_refused_before_it_is_produced() {
        let data = vec![7u8; 100_000];
        let z = zlib_compress(&data);
        let err = inflate_all(&z, 99_999).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(inflate_all(&z, 100_000).is_ok());
    }

    #[test]
    fn truncated_corrupt_and_checksum_damaged_streams_are_errors_not_panics() {
        let data = sample(60_000, 9);
        let z = zlib_compress(&data);
        for cut in [0usize, 1, 2, 3, 10, z.len() / 2, z.len() - 1] {
            assert!(inflate_all(&z[..cut], u64::MAX).is_err(), "cut {cut}");
        }
        let mut bad_sum = z.clone();
        let l = bad_sum.len();
        bad_sum[l - 1] ^= 1;
        assert_eq!(inflate_all(&bad_sum, u64::MAX).unwrap_err().kind(), io::ErrorKind::InvalidData);
        // flipping bits anywhere never panics
        let mut s = 12345u64;
        for _ in 0..120 {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut c = z.clone();
            let i = 2 + (s as usize >> 7) % (c.len() - 2);
            c[i] ^= 1 << ((s >> 3) % 8);
            let _ = inflate_all(&c, 4_000_000);
        }
        assert!(ZlibReader::new(&[0x78u8, 0x00][..], 1).is_err());
    }
}
