// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Bounded incremental DEFLATE framing and decoding. See `doc/streaming.md`.
//!
use super::{
    CompressLevel, DeflateFormat, Deflater, DeflaterBuilder, CODE_LENGTH_ORDER, DISTANCE_BASE,
    LENGTH_BASE,
};
use alloc::vec::Vec;
use core::fmt;
use irox_bits::{Bits, MutBits};
use irox_tools::hash::crc32::CRC32;

/// Why processing stopped. `BlockEnd` is a non-final DEFLATE block boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamStatus {
    NeedsInput,
    NeedsOutput,
    BlockEnd,
    Finished,
}
/// Only the reported prefixes were consumed/written. Resubmit the remaining input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct StreamProgress {
    pub consumed: usize,
    pub produced: usize,
    pub status: StreamStatus,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamErrorKind {
    InvalidData,
    UnexpectedEof,
    UnsupportedDictionary,
    InputLimit,
    OutputLimit,
    HeaderLimit,
    BlockLimit,
    WorkingMemoryLimit,
    AllocationFailure,
    CounterOverflow,
    InvalidState,
}
/// A terminal failure, including progress made before it was detected. Output
/// preceding checksum validation is provisional and must not be trusted on error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamError {
    pub kind: StreamErrorKind,
    pub consumed: usize,
    pub produced: usize,
    pub total_in: u64,
    pub total_out: u64,
}
impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "DEFLATE {:?} after {} input and {} output bytes",
            self.kind, self.total_in, self.total_out
        )
    }
}
impl core::error::Error for StreamError {}

/// Finite defaults; limits apply to one stream/member and include wrapper bytes.
/// Working memory counts codec-owned requested storage, excluding the caller's
/// buffers/source, stack, and allocator metadata/rounding. Decoder allocation is
/// fixed at construction; the legacy block adapter also charges block storage.
#[derive(Debug, Clone, Copy)]
pub struct DecoderLimits {
    pub max_input_bytes: u64,
    pub max_output_bytes: u64,
    pub max_header_bytes: u64,
    pub max_blocks: u64,
    pub max_working_memory: usize,
}
impl Default for DecoderLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 256 * 1024 * 1024,
            max_output_bytes: 256 * 1024 * 1024,
            max_header_bytes: 65536,
            max_blocks: 1_000_000,
            max_working_memory: 16 * 1024 * 1024,
        }
    }
}

// Count-based canonical decoding needs no allocation and never looks ahead into
// a trailer or subsequent member. Incomplete singleton data trees are permitted;
// code-length alphabets must be complete and distance trees may be empty.
struct Table<const N: usize> {
    counts: [u16; 16],
    first: [u16; 16],
    offsets: [u16; 16],
    symbols: [u16; N],
}
impl<const N: usize> Default for Table<N> {
    fn default() -> Self {
        Self {
            counts: [0; 16],
            first: [0; 16],
            offsets: [0; 16],
            symbols: [0; N],
        }
    }
}
impl<const N: usize> Table<N> {
    #[expect(
        clippy::indexing_slicing,
        reason = "validated lengths and enumerated array indices are bounded"
    )]
    fn build(&mut self, lengths: &[u16], header: bool) -> Result<(), StreamErrorKind> {
        if lengths.len() > N {
            return Err(StreamErrorKind::InvalidData);
        }
        self.counts.fill(0);
        for bits in lengths {
            if *bits > 15 || header && *bits > 7 {
                return Err(StreamErrorKind::InvalidData);
            }
            if *bits > 0 {
                self.counts[usize::from(*bits)] += 1;
            }
        }
        let mut remaining = 1i32;
        let mut count = 0;
        let mut code = 0;
        for bits in 1..16 {
            remaining = remaining * 2 - i32::from(self.counts[bits]);
            if remaining < 0 {
                return Err(StreamErrorKind::InvalidData);
            }
            code = (code + self.counts[bits - 1]) << 1;
            self.first[bits] = code;
            self.offsets[bits] = count;
            count += self.counts[bits];
        }
        if remaining != 0 && (header || !(count == 0 || count == 1 && self.counts[1] == 1)) {
            return Err(StreamErrorKind::InvalidData);
        }
        let mut next = self.offsets;
        for (symbol, bits) in lengths.iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            let offset = &mut next[usize::from(*bits)];
            self.symbols[usize::from(*offset)] = symbol as u16;
            *offset += 1;
        }
        Ok(())
    }
    fn is_empty(&self) -> bool {
        self.counts.iter().all(|count| *count == 0)
    }
    fn lookup(&self, bits: u8, code: u16) -> Option<u16> {
        let first = self.first.get(usize::from(bits)).copied()?;
        let count = self.counts.get(usize::from(bits)).copied()?;
        let offset = code.checked_sub(first)?;
        if offset >= count {
            return None;
        }
        self.symbols
            .get(usize::from(*self.offsets.get(usize::from(bits))? + offset))
            .copied()
    }
}
#[derive(Clone, Copy)]
enum Phase {
    Zlib(u8, u8),
    Gzip(u8),
    ExtraLen(u8, u16),
    Extra(u16),
    Name,
    Comment,
    HeaderCrc(u8, u16, u16),
    Block,
    StoredLen(u8, u16, u16),
    Stored(u16),
    Counts(u8),
    CodeLengths(usize),
    Lengths(usize),
    Repeat(usize, u16),
    Symbol,
    Length(u16, u8),
    Distance(u16),
    DistanceExtra(u16, u32, u8),
    Literal(u8),
    Copy(u16, usize),
    Trailer(usize),
    Done,
}
struct Cursor<'a> {
    input: &'a [u8],
    consumed: usize,
    output: &'a mut [u8],
    produced: usize,
}
enum Step {
    Continue,
    Input,
    Output,
    Boundary,
    Done,
}

/// Resumable decoder for one raw/zlib stream or one gzip member. Unused trailing
/// bytes remain in the supplied input slice. `Finished` verifies wrapper trailers;
/// raw DEFLATE has no checksum. No input/output references are retained.
/// ```rust
/// use irox_compression::deflate::{CompressLevel, DecoderLimits, DeflateFormat,
///     StreamDecoder, StreamEncoder, StreamError, StreamStatus};
///
/// # fn example() -> Result<(), StreamError> {
/// let input = b"hello streamed world";
/// let mut encoder = StreamEncoder::new(DeflateFormat::Zlib, CompressLevel::Default);
/// let mut encoded = Vec::new();
/// let mut position = 0;
/// loop {
///     let mut chunk = [0; 7];
///     let progress = encoder.process(&input[position..], &mut chunk, true)?;
///     position += progress.consumed;
///     encoded.extend_from_slice(&chunk[..progress.produced]);
///     if progress.status == StreamStatus::Finished { break; }
/// }
/// let mut decoder = StreamDecoder::new(DeflateFormat::Zlib, DecoderLimits::default())?;
/// let mut decoded = Vec::new();
/// position = 0;
/// loop {
///     let mut chunk = [0; 3];
///     let progress = decoder.process(&encoded[position..], &mut chunk, true)?;
///     position += progress.consumed;
///     decoded.extend_from_slice(&chunk[..progress.produced]);
///     if progress.status == StreamStatus::Finished { break; }
/// }
/// assert_eq!(decoded, input);
/// # Ok(()) }
/// # example().unwrap();
/// ```
pub struct StreamDecoder {
    format: DeflateFormat,
    limits: DecoderLimits,
    phase: Phase,
    failed: Option<StreamErrorKind>,
    total_in: u64,
    total_out: u64,
    header_bytes: u64,
    blocks: u64,
    bits: u32,
    used: u8,
    symbol: u16,
    symbol_bits: u8,
    history: Vec<u8>,
    head: usize,
    history_len: usize,
    window: usize,
    literals: Table<288>,
    distances: Table<32>,
    header: Table<19>,
    lengths: [u16; 318],
    code_lengths: [u16; 19],
    counts: [usize; 3],
    final_block: bool,
    flags: u8,
    crc: CRC32,
    header_crc: CRC32,
    adler_a: u32,
    adler_b: u32,
    trailer: [u8; 8],
}
impl StreamDecoder {
    /// Fixed storage requirement, independent of compressed/uncompressed size.
    pub const WORKING_MEMORY_BYTES: usize = core::mem::size_of::<Self>() + 32768;
    pub fn new(format: DeflateFormat, limits: DecoderLimits) -> Result<Self, StreamError> {
        let error = |kind| StreamError {
            kind,
            consumed: 0,
            produced: 0,
            total_in: 0,
            total_out: 0,
        };
        if limits.max_working_memory < Self::WORKING_MEMORY_BYTES {
            return Err(error(StreamErrorKind::WorkingMemoryLimit));
        }
        let mut history = Vec::new();
        history
            .try_reserve_exact(32768)
            .map_err(|_| error(StreamErrorKind::AllocationFailure))?;
        history.resize(32768, 0);
        Ok(Self {
            format,
            limits,
            phase: match format {
                DeflateFormat::Raw => Phase::Block,
                DeflateFormat::Zlib => Phase::Zlib(0, 0),
                DeflateFormat::Gzip => Phase::Gzip(0),
            },
            failed: None,
            total_in: 0,
            total_out: 0,
            header_bytes: 0,
            blocks: 0,
            bits: 0,
            used: 0,
            symbol: 0,
            symbol_bits: 0,
            history,
            head: 0,
            history_len: 0,
            window: 32768,
            literals: Table::default(),
            distances: Table::default(),
            header: Table::default(),
            lengths: [0; 318],
            code_lengths: [0; 19],
            counts: [0; 3],
            final_block: false,
            flags: 0,
            crc: CRC32::default(),
            header_crc: CRC32::default(),
            adler_a: 1,
            adler_b: 0,
            trailer: [0; 8],
        })
    }
    pub fn total_in(&self) -> u64 {
        self.total_in
    }
    pub fn total_out(&self) -> u64 {
        self.total_out
    }
    pub fn is_finished(&self) -> bool {
        self.failed.is_none() && matches!(self.phase, Phase::Done)
    }
    /// `end_of_input` means EOF follows this supplied slice, not that a temporary
    /// empty slice is EOF. On backpressure, resubmit its unconsumed suffix.
    /// Errors poison the decoder; their progress fields describe valid prefixes.
    pub fn process(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        end_of_input: bool,
    ) -> Result<StreamProgress, StreamError> {
        let mut cursor = Cursor {
            input,
            output,
            consumed: 0,
            produced: 0,
        };
        let status = loop {
            let step = if let Some(kind) = self.failed {
                Err(kind)
            } else {
                self.step(&mut cursor)
            };
            match step {
                Ok(Step::Continue) => (),
                Ok(Step::Input) if !end_of_input => break StreamStatus::NeedsInput,
                Ok(Step::Output) => break StreamStatus::NeedsOutput,
                Ok(Step::Boundary) => break StreamStatus::BlockEnd,
                Ok(Step::Done) => break StreamStatus::Finished,
                error => {
                    let kind = error.err().unwrap_or(StreamErrorKind::UnexpectedEof);
                    self.failed = Some(kind);
                    return Err(StreamError {
                        kind,
                        consumed: cursor.consumed,
                        produced: cursor.produced,
                        total_in: self.total_in,
                        total_out: self.total_out,
                    });
                }
            }
        };
        Ok(StreamProgress {
            consumed: cursor.consumed,
            produced: cursor.produced,
            status,
        })
    }
    fn read(&mut self, cursor: &mut Cursor<'_>, count: u8) -> Result<Option<u32>, StreamErrorKind> {
        while self.used < count {
            let Some(byte) = cursor.input.get(cursor.consumed).copied() else {
                return Ok(None);
            };
            if self.total_in >= self.limits.max_input_bytes {
                return Err(StreamErrorKind::InputLimit);
            }
            self.bits |= u32::from(byte) << self.used;
            self.used += 8;
            cursor.consumed += 1;
            self.total_in += 1;
        }
        let value = self.bits & ((1u32 << count) - 1);
        self.bits >>= count;
        self.used -= count;
        Ok(Some(value))
    }
    fn header_byte(
        &mut self,
        cursor: &mut Cursor<'_>,
        crc: bool,
    ) -> Result<Option<u8>, StreamErrorKind> {
        if self.header_bytes >= self.limits.max_header_bytes {
            return Err(StreamErrorKind::HeaderLimit);
        }
        let Some(byte) = self.read(cursor, 8)? else {
            return Ok(None);
        };
        self.header_bytes += 1;
        if crc {
            self.header_crc.update(&[byte as u8]);
        }
        Ok(Some(byte as u8))
    }
    fn read_symbol(
        &mut self,
        cursor: &mut Cursor<'_>,
        which: u8,
    ) -> Result<Option<u16>, StreamErrorKind> {
        loop {
            let Some(bit) = self.read(cursor, 1)? else {
                return Ok(None);
            };
            self.symbol = (self.symbol << 1) | bit as u16;
            self.symbol_bits += 1;
            let symbol = match which {
                0 => self.literals.lookup(self.symbol_bits, self.symbol),
                1 => self.distances.lookup(self.symbol_bits, self.symbol),
                _ => self.header.lookup(self.symbol_bits, self.symbol),
            };
            if let Some(symbol) = symbol {
                self.symbol = 0;
                self.symbol_bits = 0;
                return Ok(Some(symbol));
            }
            if self.symbol_bits == 15 {
                return Err(StreamErrorKind::InvalidData);
            }
        }
    }
    fn ensure_output(&self, count: u64) -> Result<(), StreamErrorKind> {
        if self
            .total_out
            .checked_add(count)
            .is_none_or(|n| n > self.limits.max_output_bytes)
        {
            Err(StreamErrorKind::OutputLimit)
        } else {
            Ok(())
        }
    }
    #[expect(
        clippy::indexing_slicing,
        reason = "history and output positions are checked before emission"
    )]
    fn emit(&mut self, byte: u8, cursor: &mut Cursor<'_>) {
        cursor.output[cursor.produced] = byte;
        cursor.produced += 1;
        self.history[self.head] = byte;
        self.head = (self.head + 1) & 32767;
        self.history_len = (self.history_len + 1).min(32768);
        self.total_out += 1;
        match self.format {
            DeflateFormat::Raw => (),
            DeflateFormat::Zlib => {
                self.adler_a = (self.adler_a + u32::from(byte)) % 65521;
                self.adler_b = (self.adler_b + self.adler_a) % 65521;
            }
            DeflateFormat::Gzip => self.crc.update(&[byte]),
        }
    }
    fn gzip_next(&mut self) {
        self.phase = if self.flags & 4 != 0 {
            self.flags &= !4;
            Phase::ExtraLen(0, 0)
        } else if self.flags & 8 != 0 {
            self.flags &= !8;
            Phase::Name
        } else if self.flags & 16 != 0 {
            self.flags &= !16;
            Phase::Comment
        } else if self.flags & 2 != 0 {
            self.flags &= !2;
            Phase::HeaderCrc(
                0,
                0,
                core::mem::take(&mut self.header_crc).finalize() as u16,
            )
        } else {
            Phase::Block
        };
    }
    fn end_block(&mut self) -> Step {
        if self.final_block {
            self.bits = 0;
            self.used = 0;
            if self.format == DeflateFormat::Raw {
                self.phase = Phase::Done;
                Step::Done
            } else {
                self.phase = Phase::Trailer(0);
                Step::Continue
            }
        } else {
            self.phase = Phase::Block;
            Step::Boundary
        }
    }
    // State fields contain validated symbol indices and bit counts. Each phase
    // commits only after an atomic field is available, retaining partial bits.
    #[expect(
        clippy::indexing_slicing,
        reason = "phase indices and RFC symbol ranges are validated before indexing"
    )]
    fn step(&mut self, cursor: &mut Cursor<'_>) -> Result<Step, StreamErrorKind> {
        macro_rules! read {
            ($n:expr) => {
                match self.read(cursor, $n)? {
                    Some(v) => v,
                    None => return Ok(Step::Input),
                }
            };
        }
        macro_rules! header {
            ($crc:expr) => {
                match self.header_byte(cursor, $crc)? {
                    Some(v) => v,
                    None => return Ok(Step::Input),
                }
            };
        }
        macro_rules! symbol {
            ($which:expr) => {
                match self.read_symbol(cursor, $which)? {
                    Some(v) => v,
                    None => return Ok(Step::Input),
                }
            };
        }
        match self.phase {
            Phase::Zlib(index, cmf) => {
                let byte = header!(false);
                if index == 0 {
                    self.phase = Phase::Zlib(1, byte);
                } else {
                    if cmf & 15 != 8
                        || cmf >> 4 > 7
                        || (u16::from(cmf) * 256 + u16::from(byte)) % 31 != 0
                    {
                        return Err(StreamErrorKind::InvalidData);
                    }
                    if byte & 32 != 0 {
                        return Err(StreamErrorKind::UnsupportedDictionary);
                    }
                    self.window = 1 << ((cmf >> 4) + 8);
                    self.phase = Phase::Block;
                }
            }
            Phase::Gzip(index) => {
                let byte = header!(true);
                if (index == 0 && byte != 0x1f)
                    || (index == 1 && byte != 0x8b)
                    || (index == 2 && byte != 8)
                    || (index == 3 && byte & 0xe0 != 0)
                {
                    return Err(StreamErrorKind::InvalidData);
                }
                if index == 3 {
                    self.flags = byte;
                }
                if index == 9 {
                    self.gzip_next();
                } else {
                    self.phase = Phase::Gzip(index + 1);
                }
            }
            Phase::ExtraLen(index, value) => {
                let byte = header!(true);
                let value = value | (u16::from(byte) << (index * 8));
                if index == 0 {
                    self.phase = Phase::ExtraLen(1, value);
                } else {
                    self.phase = Phase::Extra(value);
                }
            }
            Phase::Extra(remaining) => {
                if remaining == 0 {
                    self.gzip_next();
                } else {
                    header!(true);
                    self.phase = Phase::Extra(remaining - 1);
                }
            }
            Phase::Name | Phase::Comment => {
                if header!(true) == 0 {
                    self.gzip_next();
                }
            }
            Phase::HeaderCrc(index, value, expected) => {
                let value = value | (u16::from(header!(false)) << (index * 8));
                if index == 0 {
                    self.phase = Phase::HeaderCrc(1, value, expected);
                } else {
                    if value != expected {
                        return Err(StreamErrorKind::InvalidData);
                    }
                    self.gzip_next();
                }
            }
            Phase::Block => {
                if self.blocks >= self.limits.max_blocks {
                    return Err(StreamErrorKind::BlockLimit);
                }
                let bits = read!(3);
                self.blocks += 1;
                self.final_block = bits & 1 != 0;
                match bits >> 1 {
                    0 => {
                        self.bits = 0;
                        self.used = 0;
                        self.phase = Phase::StoredLen(0, 0, 0);
                    }
                    1 => {
                        for (symbol, bits) in self.lengths.iter_mut().take(288).enumerate() {
                            *bits = match symbol {
                                144..=255 => 9,
                                256..=279 => 7,
                                _ => 8,
                            };
                        }
                        self.literals.build(&self.lengths[..288], false)?;
                        self.distances.build(&[5; 32], false)?;
                        self.phase = Phase::Symbol;
                    }
                    2 => {
                        self.counts = [0; 3];
                        self.code_lengths.fill(0);
                        self.phase = Phase::Counts(0);
                    }
                    _ => return Err(StreamErrorKind::InvalidData),
                }
            }
            Phase::StoredLen(index, mut len, mut nlen) => {
                let byte = read!(8) as u16;
                if index < 2 {
                    len |= byte << (index * 8);
                } else {
                    nlen |= byte << ((index - 2) * 8);
                }
                if index == 3 {
                    if len != !nlen {
                        return Err(StreamErrorKind::InvalidData);
                    }
                    self.ensure_output(u64::from(len))?;
                    self.phase = Phase::Stored(len);
                } else {
                    self.phase = Phase::StoredLen(index + 1, len, nlen);
                }
            }
            Phase::Stored(remaining) => {
                if remaining == 0 {
                    return Ok(self.end_block());
                }
                if cursor.produced == cursor.output.len() {
                    return Ok(Step::Output);
                }
                let byte = read!(8) as u8;
                self.emit(byte, cursor);
                self.phase = Phase::Stored(remaining - 1);
            }
            Phase::Counts(index) => {
                let value = read!(if index == 2 { 4 } else { 5 }) as usize;
                self.counts[usize::from(index)] = value
                    + match index {
                        0 => 257,
                        1 => 1,
                        _ => 4,
                    };
                if self.counts[0] > 286 {
                    return Err(StreamErrorKind::InvalidData);
                }
                self.phase = if index == 2 {
                    Phase::CodeLengths(0)
                } else {
                    Phase::Counts(index + 1)
                };
            }
            Phase::CodeLengths(index) => {
                self.code_lengths[CODE_LENGTH_ORDER[index]] = read!(3) as u16;
                if index + 1 == self.counts[2] {
                    self.header.build(&self.code_lengths, true)?;
                    self.phase = Phase::Lengths(0);
                } else {
                    self.phase = Phase::CodeLengths(index + 1);
                }
            }
            Phase::Lengths(index) => {
                if index == self.counts[0] + self.counts[1] {
                    if self.lengths[256] == 0 {
                        return Err(StreamErrorKind::InvalidData);
                    }
                    self.literals
                        .build(&self.lengths[..self.counts[0]], false)?;
                    self.distances
                        .build(&self.lengths[self.counts[0]..index], false)?;
                    self.phase = Phase::Symbol;
                } else {
                    let code = symbol!(2);
                    if code <= 15 {
                        self.lengths[index] = code;
                        self.phase = Phase::Lengths(index + 1);
                    } else {
                        if code == 16 && index == 0 {
                            return Err(StreamErrorKind::InvalidData);
                        }
                        self.phase = Phase::Repeat(index, code);
                    }
                }
            }
            Phase::Repeat(index, code) => {
                let count = read!(match code {
                    16 => 2,
                    17 => 3,
                    _ => 7,
                }) as usize
                    + if code == 18 { 11 } else { 3 };
                if count > self.counts[0] + self.counts[1] - index {
                    return Err(StreamErrorKind::InvalidData);
                }
                let value = if code == 16 {
                    self.lengths[index - 1]
                } else {
                    0
                };
                self.lengths[index..index + count].fill(value);
                self.phase = Phase::Lengths(index + count);
            }
            Phase::Symbol => {
                let code = symbol!(0);
                match code {
                    0..=255 => {
                        self.ensure_output(1)?;
                        self.phase = Phase::Literal(code as u8);
                    }
                    256 => return Ok(self.end_block()),
                    257..=285 => {
                        let bits = if (265..=284).contains(&code) {
                            ((code - 257) / 4 - 1) as u8
                        } else {
                            0
                        };
                        self.phase = Phase::Length(LENGTH_BASE[usize::from(code - 257)], bits);
                    }
                    _ => return Err(StreamErrorKind::InvalidData),
                }
            }
            Phase::Length(base, bits) => {
                let length = base + read!(bits) as u16;
                self.phase = Phase::Distance(length);
            }
            Phase::Distance(length) => {
                if self.distances.is_empty() {
                    return Err(StreamErrorKind::InvalidData);
                }
                let code = symbol!(1);
                if code > 29 {
                    return Err(StreamErrorKind::InvalidData);
                }
                self.phase = Phase::DistanceExtra(
                    length,
                    DISTANCE_BASE[usize::from(code)],
                    if code >= 4 { (code / 2 - 1) as u8 } else { 0 },
                );
            }
            Phase::DistanceExtra(length, base, bits) => {
                let distance = base as usize + read!(bits) as usize;
                if distance > self.history_len || distance > self.window {
                    return Err(StreamErrorKind::InvalidData);
                }
                self.ensure_output(u64::from(length))?;
                self.phase = Phase::Copy(length, distance);
            }
            Phase::Literal(byte) => {
                if cursor.produced == cursor.output.len() {
                    return Ok(Step::Output);
                }
                self.emit(byte, cursor);
                self.phase = Phase::Symbol;
            }
            Phase::Copy(remaining, distance) => {
                if remaining == 0 {
                    self.phase = Phase::Symbol;
                } else {
                    if cursor.produced == cursor.output.len() {
                        return Ok(Step::Output);
                    }
                    let byte = self.history[(self.head + 32768 - distance) & 32767];
                    self.emit(byte, cursor);
                    self.phase = Phase::Copy(remaining - 1, distance);
                }
            }
            Phase::Trailer(index) => {
                self.trailer[index] = read!(8) as u8;
                if index + 1
                    < if self.format == DeflateFormat::Gzip {
                        8
                    } else {
                        4
                    }
                {
                    self.phase = Phase::Trailer(index + 1);
                } else {
                    let [a, b, c, d, e, f, g, h] = self.trailer;
                    let valid = if self.format == DeflateFormat::Zlib {
                        u32::from_be_bytes([a, b, c, d]) == (self.adler_b << 16) | self.adler_a
                    } else {
                        u32::from_le_bytes([a, b, c, d])
                            == core::mem::take(&mut self.crc).finalize()
                            && u32::from_le_bytes([e, f, g, h]) == self.total_out as u32
                    };
                    if !valid {
                        return Err(StreamErrorKind::InvalidData);
                    }
                    self.phase = Phase::Done;
                    return Ok(Step::Done);
                }
            }
            Phase::Done => return Ok(Step::Done),
        }
        Ok(Step::Continue)
    }
}

/// Bounded encoder adapter. At most one encoded 32 KiB input block is queued;
/// processing drains it before accepting another block. Encoding scratch storage
/// is bounded by block size, but uses the existing allocator-backed encoder.
pub struct StreamEncoder {
    inner: Deflater,
    total_in: u64,
    total_out: u64,
    ending: bool,
    failed: Option<StreamErrorKind>,
}
impl StreamEncoder {
    pub fn new(format: DeflateFormat, level: CompressLevel) -> Self {
        Self {
            inner: DeflaterBuilder::default()
                .set_format(format)
                .set_compression_level(level)
                .build(),
            total_in: 0,
            total_out: 0,
            ending: false,
            failed: None,
        }
    }
    pub fn total_in(&self) -> u64 {
        self.total_in
    }
    pub fn total_out(&self) -> u64 {
        self.total_out
    }
    pub fn is_finished(&self) -> bool {
        self.failed.is_none() && self.ending && self.inner.pending_output() == 0
    }
    /// Accept finish only once all supplied input has been consumed. Until then,
    /// resubmit the suffix with `end_of_input=true`. Further input after accepted
    /// finish is an error. Empty input with false is a temporary input boundary.
    pub fn process(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        end_of_input: bool,
    ) -> Result<StreamProgress, StreamError> {
        let (mut consumed, mut produced) = (0, 0);
        let result = (|| {
            if let Some(kind) = self.failed {
                return Err(kind);
            }
            if self.ending && !input.is_empty() {
                return Err(StreamErrorKind::InvalidState);
            }
            loop {
                while self.inner.pending_output() > 0 {
                    let Some(dest) = output.get_mut(produced) else {
                        return Ok(StreamStatus::NeedsOutput);
                    };
                    let Some(total) = self.total_out.checked_add(1) else {
                        return Err(StreamErrorKind::CounterOverflow);
                    };
                    *dest = self
                        .inner
                        .next_u8()
                        .map_err(|_| StreamErrorKind::InvalidState)?
                        .ok_or(StreamErrorKind::InvalidState)?;
                    produced += 1;
                    self.total_out = total;
                }
                if self.ending {
                    return Ok(StreamStatus::Finished);
                }
                if let Some(byte) = input.get(consumed) {
                    let Some(total) = self.total_in.checked_add(1) else {
                        return Err(StreamErrorKind::CounterOverflow);
                    };
                    self.inner
                        .write_u8(*byte)
                        .map_err(|_| StreamErrorKind::InvalidState)?;
                    consumed += 1;
                    self.total_in = total;
                } else if end_of_input {
                    self.inner
                        .finish()
                        .map_err(|_| StreamErrorKind::InvalidState)?;
                    self.ending = true;
                } else {
                    return Ok(StreamStatus::NeedsInput);
                }
            }
        })();
        match result {
            Ok(status) => Ok(StreamProgress {
                consumed,
                produced,
                status,
            }),
            Err(kind) => {
                self.failed = Some(kind);
                Err(StreamError {
                    kind,
                    consumed,
                    produced,
                    total_in: self.total_in,
                    total_out: self.total_out,
                })
            }
        }
    }
    /// Request a sync point. `false` means queued output must first be drained;
    /// no flush was performed. Further input is accepted after a successful flush.
    pub fn sync_flush(&mut self) -> Result<bool, StreamError> {
        if self.failed.is_some() || self.ending {
            let kind = self.failed.unwrap_or(StreamErrorKind::InvalidState);
            self.failed = Some(kind);
            return Err(StreamError {
                kind,
                consumed: 0,
                produced: 0,
                total_in: self.total_in,
                total_out: self.total_out,
            });
        }
        if self.inner.pending_output() > 0 {
            return Ok(false);
        }
        if self.inner.flush().is_err() {
            self.failed = Some(StreamErrorKind::InvalidState);
            return Err(StreamError {
                kind: StreamErrorKind::InvalidState,
                consumed: 0,
                produced: 0,
                total_in: self.total_in,
                total_out: self.total_out,
            });
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_and_incomplete_tables() {
        let mut table = Table::<288>::default();
        for lengths in [&[1, 1, 1][..], &[2, 2][..], &[16][..]] {
            assert_eq!(
                table.build(lengths, false),
                Err(StreamErrorKind::InvalidData)
            );
        }
        assert_eq!(table.build(&[1], true), Err(StreamErrorKind::InvalidData));
        assert_eq!(table.build(&[], true), Err(StreamErrorKind::InvalidData));
        assert_eq!(table.build(&[0], false), Ok(()));
        assert_eq!(table.build(&[1], false), Ok(()));
        assert_eq!(table.lookup(1, 0), Some(0));
        assert_eq!(table.lookup(1, 1), None);
        let mut decoder = StreamDecoder::new(DeflateFormat::Raw, DecoderLimits::default()).unwrap();
        decoder.phase = Phase::Distance(3);
        let error = decoder.process(&[], &mut [], false).unwrap_err();
        assert_eq!(error.kind, StreamErrorKind::InvalidData);
        assert_eq!(error.consumed, 0);
        assert_eq!(
            Table::<19>::default().build(&[1; 20], true),
            Err(StreamErrorKind::InvalidData)
        );
    }
    #[test]
    fn counter_boundaries_do_not_wrap_and_gzip_isize_does() {
        let limits = DecoderLimits {
            max_input_bytes: u64::MAX,
            max_output_bytes: u64::MAX,
            ..DecoderLimits::default()
        };
        let mut decoder = StreamDecoder::new(DeflateFormat::Raw, limits).unwrap();
        decoder.total_in = u64::MAX;
        assert_eq!(
            decoder.process(&[3, 0], &mut [], true).unwrap_err().kind,
            StreamErrorKind::InputLimit
        );
        let mut decoder = StreamDecoder::new(DeflateFormat::Raw, limits).unwrap();
        decoder.total_out = u64::MAX;
        assert_eq!(
            decoder
                .process(&[0x73, 4, 0], &mut [0; 1], true)
                .unwrap_err()
                .kind,
            StreamErrorKind::OutputLimit
        );
        assert_eq!(decoder.total_out(), u64::MAX);
        let mut encoder = StreamEncoder::new(DeflateFormat::Raw, CompressLevel::Default);
        encoder.total_in = u64::MAX;
        assert_eq!(
            encoder.process(b"x", &mut [], false).unwrap_err().kind,
            StreamErrorKind::CounterOverflow
        );
        let mut encoder = StreamEncoder::new(DeflateFormat::Raw, CompressLevel::Default);
        encoder.inner.finish().unwrap();
        encoder.total_out = u64::MAX;
        let e = encoder.process(&[], &mut [0; 1], false).unwrap_err();
        assert_eq!(e.kind, StreamErrorKind::CounterOverflow);
        assert_eq!(e.produced, 0);
        let mut decoder = StreamDecoder::new(DeflateFormat::Gzip, limits).unwrap();
        decoder.phase = Phase::Trailer(0);
        decoder.total_out = u64::from(u32::MAX) + 3;
        // Empty CRC and an ISIZE of 2 validate modulo 2^32, not total_out == 2.
        let p = decoder
            .process(&[0, 0, 0, 0, 2, 0, 0, 0], &mut [], true)
            .unwrap();
        assert_eq!(p.status, StreamStatus::Finished);
        assert_eq!(decoder.total_out(), 4294967298);
    }
}
