// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Bounded-block LZ77 encoder choosing stored, fixed, or dynamic Huffman blocks.
use super::huffman::{Code, Codes};
use super::{CompressLevel, CODE_LENGTH_ORDER, DISTANCE_BASE, LENGTH_BASE};
use alloc::{collections::VecDeque, vec, vec::Vec};
use irox_bits::{Bits, BitsError, BitsErrorKind, MutBits};
use irox_tools::hash::crc32::CRC32;

const BLOCK_SIZE: usize = 32768;

/// Framing around the RFC 1951 bitstream.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DeflateFormat {
    /// Raw DEFLATE, suitable for ZIP method 8.
    #[default]
    Raw,
    /// RFC 1950 framing and Adler-32, suitable for PNG IDAT data.
    Zlib,
    /// A deterministic RFC 1952 member with CRC-32 and input size.
    Gzip,
}

#[derive(Default)]
pub struct DeflaterBuilder {
    level: CompressLevel,
    format: DeflateFormat,
}
impl DeflaterBuilder {
    pub fn set_compression_level(&mut self, level: CompressLevel) -> &mut Self {
        self.level = level;
        self
    }
    /// Compatibility selector: true selects zlib; false selects raw DEFLATE.
    pub fn set_write_zlib_header(&mut self, enabled: bool) -> &mut Self {
        self.format = if enabled {
            DeflateFormat::Zlib
        } else {
            DeflateFormat::Raw
        };
        self
    }
    pub fn set_format(&mut self, format: DeflateFormat) -> &mut Self {
        self.format = format;
        self
    }
    #[must_use]
    pub fn build(&self) -> Deflater {
        Deflater {
            compression_level: self.level,
            format: self.format,
            ..Deflater::default()
        }
    }
}

/// Incremental encoder requiring only `alloc` (including on wasm32).
///
/// Write input through [`MutBits`], drain available encoded bytes through [`Bits`],
/// then call [`Self::finish`] and drain again. `None` from `next_u8` means that
/// the output queue is currently empty, not necessarily that encoding is finished.
/// Input is processed in 32 KiB blocks; matches do not cross encoder blocks.
/// Drain output regularly to bound memory. Dropping does not finalize the stream.
/// Compression levels select bounded match-search effort, not a guaranteed ratio.
pub struct Deflater {
    input: Vec<u8>,
    output: VecDeque<u8>,
    compression_level: CompressLevel,
    format: DeflateFormat,
    started: bool,
    finished: bool,
    byte: u8,
    used: u8,
    adler_a: u32,
    adler_b: u32,
    crc: CRC32,
    size: u32,
}
impl Default for Deflater {
    fn default() -> Self {
        Self {
            input: Vec::new(),
            output: VecDeque::new(),
            compression_level: CompressLevel::default(),
            format: DeflateFormat::Raw,
            started: false,
            finished: false,
            byte: 0,
            used: 0,
            adler_a: 1,
            adler_b: 0,
            crc: CRC32::default(),
            size: 0,
        }
    }
}
impl Deflater {
    pub(super) fn pending_output(&self) -> usize {
        self.output.len()
    }
    #[must_use]
    pub fn new(format: DeflateFormat) -> Self {
        Self {
            format,
            ..Self::default()
        }
    }
    fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        match self.format {
            DeflateFormat::Raw => (),
            DeflateFormat::Zlib => self.output.extend([0x78, 0x01]),
            DeflateFormat::Gzip => self.output.extend([0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255]),
        }
    }
    fn bits(&mut self, value: u32, count: u8) {
        for bit in 0..count {
            self.byte |= (((value >> bit) & 1) as u8) << self.used;
            self.used += 1;
            if self.used == 8 {
                self.align();
            }
        }
    }
    fn align(&mut self) {
        if self.used > 0 {
            self.output.push_back(self.byte);
            self.byte = 0;
            self.used = 0;
        }
    }
    fn huffman(&mut self, code: Code) {
        debug_assert!(
            (1..=15).contains(&code.bits),
            "emitted symbol must have a code"
        );
        self.bits(u32::from(code.value), code.bits);
    }
    fn symbol(&mut self, symbol: u16, table: Option<&Codes>) {
        if let Some(table) = table {
            self.huffman(table.code(usize::from(symbol)));
        } else {
            let (code, bits) = fixed_code(symbol);
            self.bits(code.reverse_bits() >> (32 - bits), bits);
        }
    }
    fn stored(&mut self, data: &[u8], final_block: bool) {
        self.bits(u32::from(final_block), 3);
        self.align();
        let len = data.len() as u16; // All callers bound data to BLOCK_SIZE.
        self.output.extend(len.to_le_bytes());
        self.output.extend((!len).to_le_bytes());
        self.output.extend(data);
    }
    fn block(&mut self, final_block: bool) {
        self.start();
        let data = core::mem::take(&mut self.input);
        let tokens = if data.is_empty() || self.compression_level == CompressLevel::None {
            Vec::new()
        } else {
            tokenize(&data, self.compression_level)
        };
        if self.compression_level == CompressLevel::None {
            self.stored(&data, final_block);
        } else if tokens.is_empty() {
            // The 10-bit fixed empty block beats any dynamic or stored header.
            self.compressed(&tokens, None, final_block);
        } else {
            let stats = Statistics::new(&tokens);
            let fixed_cost = stats.fixed_cost();
            // Even an empty dynamic header needs 29 bits before any symbols.
            let dynamic = (fixed_cost > 29).then(|| Dynamic::new(&stats));
            let kind = choose_block(
                self.used,
                data.len(),
                fixed_cost,
                dynamic.as_ref().map(|d| d.cost),
                final_block,
            );
            match kind {
                BlockKind::Stored => self.stored(&data, final_block),
                BlockKind::Fixed => self.compressed(&tokens, None, final_block),
                BlockKind::Dynamic => {
                    if let Some(dynamic) = &dynamic {
                        self.compressed(&tokens, Some(dynamic), final_block);
                    }
                }
            }
        }
        self.input = data;
        self.input.clear();
    }
    fn compressed(&mut self, tokens: &[Token], dynamic: Option<&Dynamic>, final_block: bool) {
        self.bits(
            u32::from(final_block) | if dynamic.is_some() { 4 } else { 2 },
            3,
        );
        if let Some(dynamic) = dynamic {
            self.bits((dynamic.literal_count - 257) as u32, 5);
            self.bits((dynamic.distance_count - 1) as u32, 5);
            self.bits((dynamic.header_count - 4) as u32, 4);
            for symbol in CODE_LENGTH_ORDER.iter().take(dynamic.header_count) {
                self.bits(u32::from(dynamic.header.code(*symbol).bits), 3);
            }
            for run in &dynamic.runs {
                self.huffman(dynamic.header.code(usize::from(run.symbol)));
                self.bits(u32::from(run.extra), run.bits);
            }
        }
        let literals = dynamic.map(|d| &d.literals);
        for token in tokens {
            match *token {
                Token::Literal(v) => self.symbol(u16::from(v), literals),
                Token::Match { length, distance } => {
                    let (lcode, lbits, lextra) = length_code(length);
                    self.symbol(lcode, literals);
                    self.bits(lextra, lbits);
                    let (dcode, dbits, dextra) = distance_code(distance);
                    if let Some(dynamic) = dynamic {
                        self.huffman(dynamic.distances.code(dcode as usize));
                    } else {
                        self.bits(dcode.reverse_bits() >> 27, 5);
                    }
                    self.bits(dextra, dbits);
                }
            }
        }
        self.symbol(256, literals);
    }
    /// Emit pending input and a byte-aligned sync point. More input may follow.
    pub fn flush(&mut self) -> Result<(), BitsError> {
        if self.finished {
            return Ok(());
        }
        if !self.input.is_empty() {
            self.block(false);
        }
        self.start();
        self.stored(&[], false);
        Ok(())
    }
    /// Emit the final block and wrapper trailer. Idempotent; further writes fail.
    pub fn finish(&mut self) -> Result<(), BitsError> {
        if self.finished {
            return Ok(());
        }
        self.block(true);
        self.align();
        match self.format {
            DeflateFormat::Raw => (),
            DeflateFormat::Zlib => self
                .output
                .extend(((self.adler_b << 16) | self.adler_a).to_be_bytes()),
            DeflateFormat::Gzip => {
                self.output
                    .extend(core::mem::take(&mut self.crc).finalize().to_le_bytes());
                self.output.extend(self.size.to_le_bytes());
            }
        }
        self.finished = true;
        Ok(())
    }
    /// Finish and return the encoded bytes that have not already been drained.
    pub fn into_bytes(mut self) -> Result<Vec<u8>, BitsError> {
        self.finish()?;
        Ok(self.output.into_iter().collect())
    }
}
impl MutBits for Deflater {
    fn write_u8(&mut self, value: u8) -> Result<(), BitsError> {
        if self.finished {
            return Err(BitsErrorKind::InvalidInput.into());
        }
        self.input.push(value);
        self.size = self.size.wrapping_add(1);
        match self.format {
            DeflateFormat::Zlib => {
                self.adler_a = (self.adler_a + u32::from(value)) % 65521;
                self.adler_b = (self.adler_b + self.adler_a) % 65521;
            }
            DeflateFormat::Gzip => self.crc.update(&[value]),
            DeflateFormat::Raw => (),
        }
        if self.input.len() == BLOCK_SIZE {
            self.block(false);
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), BitsError> {
        Deflater::flush(self)
    }
}
impl Bits for Deflater {
    fn next_u8(&mut self) -> Result<Option<u8>, BitsError> {
        Ok(self.output.pop_front())
    }
}
fn fixed_code(symbol: u16) -> (u32, u8) {
    match symbol {
        0..=143 => (u32::from(symbol) + 0x30, 8),
        144..=255 => (u32::from(symbol) - 144 + 0x190, 9),
        256..=279 => (u32::from(symbol) - 256, 7),
        _ => (u32::from(symbol) - 280 + 0xc0, 8),
    }
}
fn length_code(length: usize) -> (u16, u8, u32) {
    let idx = LENGTH_BASE
        .iter()
        .rposition(|base| usize::from(*base) <= length)
        .unwrap_or(0);
    let base = LENGTH_BASE.get(idx).copied().unwrap_or(3);
    let bits = if (8..28).contains(&idx) {
        (idx / 4 - 1) as u8
    } else {
        0
    };
    (257 + idx as u16, bits, (length - usize::from(base)) as u32)
}
fn distance_code(distance: usize) -> (u32, u8, u32) {
    let idx = DISTANCE_BASE
        .iter()
        .rposition(|base| *base as usize <= distance)
        .unwrap_or(0);
    let base = DISTANCE_BASE.get(idx).copied().unwrap_or(1);
    let bits = if idx >= 4 { (idx / 2 - 1) as u8 } else { 0 };
    (idx as u32, bits, (distance - base as usize) as u32)
}
enum Token {
    Literal(u8),
    Match { length: usize, distance: usize },
}
fn hash(data: &[u8], pos: usize) -> Option<usize> {
    let bytes = data.get(pos..pos + 3)?;
    Some(
        bytes
            .iter()
            .fold(0usize, |hash, byte| (hash * 31 + usize::from(*byte)) & 4095),
    )
}
fn tokenize(data: &[u8], level: CompressLevel) -> Vec<Token> {
    let effort = match level {
        CompressLevel::None => 0,
        CompressLevel::BestSpeed => 4,
        CompressLevel::Default => 32,
        CompressLevel::BestCompression => 128,
        CompressLevel::UberCompression => 256,
    };
    let mut heads = vec![usize::MAX; 4096];
    let mut previous = vec![usize::MAX; data.len()];
    let mut tokens = Vec::new();
    let mut pos = 0;
    while let Some(value) = data.get(pos).copied() {
        let mut best = (0, 0);
        if let Some(key) = hash(data, pos) {
            let mut candidate = heads.get(key).copied().unwrap_or(usize::MAX);
            for _ in 0..effort {
                if candidate == usize::MAX {
                    break;
                }
                let mut len = 0;
                while len < 258
                    && pos + len < data.len()
                    && data.get(candidate + len) == data.get(pos + len)
                {
                    len += 1;
                }
                if len >= 3 && len > best.0 {
                    best = (len, pos - candidate);
                }
                if len == 258 {
                    break;
                }
                candidate = previous.get(candidate).copied().unwrap_or(usize::MAX);
            }
        }
        let count = if best.0 >= 3 {
            tokens.push(Token::Match {
                length: best.0,
                distance: best.1,
            });
            best.0
        } else {
            tokens.push(Token::Literal(value));
            1
        };
        for idx in pos..pos + count {
            if let Some(key) = hash(data, idx) {
                if let (Some(head), Some(prev)) = (heads.get_mut(key), previous.get_mut(idx)) {
                    *prev = *head;
                    *head = idx;
                }
            }
        }
        pos += count;
    }
    tokens
}

struct Statistics {
    literals: [u32; 286],
    distances: [u32; 30],
    extra_bits: usize,
    fixed_bits: usize,
}
impl Statistics {
    #[expect(
        clippy::indexing_slicing,
        reason = "token symbols are bounded by RFC length/distance mappings"
    )]
    fn new(tokens: &[Token]) -> Self {
        let mut out = Self {
            literals: [0; 286],
            distances: [0; 30],
            extra_bits: 0,
            fixed_bits: 10, // Three header bits and the seven-bit fixed EOB.
        };
        out.literals[256] = 1; // Every compressed block has an end-of-block symbol.
        for token in tokens {
            match *token {
                Token::Literal(v) => {
                    out.literals[usize::from(v)] += 1;
                    out.fixed_bits += usize::from(fixed_code(u16::from(v)).1);
                }
                Token::Match { length, distance } => {
                    let (lcode, lbits, _) = length_code(length);
                    let (dcode, dbits, _) = distance_code(distance);
                    out.literals[usize::from(lcode)] += 1;
                    out.distances[dcode as usize] += 1;
                    out.extra_bits += usize::from(lbits + dbits);
                    out.fixed_bits += usize::from(fixed_code(lcode).1 + 5 + lbits + dbits);
                }
            }
        }
        out
    }
    fn fixed_cost(&self) -> usize {
        self.fixed_bits
    }
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum BlockKind {
    Stored,
    Fixed,
    Dynamic,
}
fn padded_cost(used: u8, cost: usize, final_block: bool) -> usize {
    cost + if final_block {
        (8 - (usize::from(used) + cost) % 8) % 8
    } else {
        0
    }
}
fn choose_block(
    used: u8,
    len: usize,
    fixed: usize,
    dynamic: Option<usize>,
    final_block: bool,
) -> BlockKind {
    let stored = 3 + (8 - (usize::from(used) + 3) % 8) % 8 + 32 + len * 8;
    let fixed = padded_cost(used, fixed, final_block);
    let dynamic = dynamic
        .map(|cost| padded_cost(used, cost, final_block))
        .unwrap_or(usize::MAX);
    if stored < fixed && stored <= dynamic {
        BlockKind::Stored
    } else if dynamic < fixed {
        BlockKind::Dynamic
    } else {
        BlockKind::Fixed
    } // Prefer the simpler header on ties.
}

struct Run {
    symbol: u8,
    extra: u8,
    bits: u8,
}
// Runs span the concatenated literal/distance lengths, including the boundary.
fn length_runs(lengths: &[u8]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(value) = lengths.get(pos).copied() {
        let mut count = lengths
            .iter()
            .skip(pos)
            .take_while(|v| **v == value)
            .count();
        pos += count;
        if value == 0 {
            while count >= 11 {
                let n = count.min(138);
                out.push(Run {
                    symbol: 18,
                    extra: (n - 11) as u8,
                    bits: 7,
                });
                count -= n;
            }
            if count >= 3 {
                let n = count.min(10);
                out.push(Run {
                    symbol: 17,
                    extra: (n - 3) as u8,
                    bits: 3,
                });
                count -= n;
            }
        } else {
            out.push(Run {
                symbol: value,
                extra: 0,
                bits: 0,
            });
            count -= 1;
            while count >= 3 {
                let n = count.min(6);
                out.push(Run {
                    symbol: 16,
                    extra: (n - 3) as u8,
                    bits: 2,
                });
                count -= n;
            }
        }
        out.extend((0..count).map(|_| Run {
            symbol: value,
            extra: 0,
            bits: 0,
        }));
    }
    out
}
struct Dynamic {
    literals: Codes,
    distances: Codes,
    header: Codes,
    literal_count: usize,
    distance_count: usize,
    header_count: usize,
    runs: Vec<Run>,
    /// Complete cost, including the three block bits, trees, EOB, and extra bits.
    cost: usize,
}
impl Dynamic {
    #[expect(
        clippy::indexing_slicing,
        reason = "fixed-size symbol alphabets and trimmed lengths are bounded"
    )]
    fn new(stats: &Statistics) -> Self {
        let literals = Codes::new(&stats.literals, 15);
        let mut distances = stats.distances;
        if distances.iter().all(|v| *v == 0) {
            distances[0] = 1;
        }
        let distances = Codes::new(&distances, 15);
        let literal_count = literals
            .lengths
            .iter()
            .rposition(|v| *v > 0)
            .map_or(257, |n| (n + 1).max(257));
        let distance_count = distances
            .lengths
            .iter()
            .rposition(|v| *v > 0)
            .map_or(1, |n| n + 1);
        let mut lengths = literals.lengths[..literal_count].to_vec();
        lengths.extend_from_slice(&distances.lengths[..distance_count]);
        let runs = length_runs(&lengths);
        let mut frequencies = [0; 19];
        for run in &runs {
            frequencies[usize::from(run.symbol)] += 1;
        }
        // Code-length alphabets must be complete, unlike singleton data trees.
        if frequencies.iter().filter(|v| **v > 0).count() == 1 {
            if let Some(unused) = frequencies.iter_mut().find(|v| **v == 0) {
                *unused = 1;
            }
        }
        let header = Codes::new(&frequencies, 7);
        let header_count = CODE_LENGTH_ORDER
            .iter()
            .rposition(|symbol| header.code(*symbol).bits > 0)
            .map_or(4, |n| (n + 1).max(4));
        let cost = 3
            + 14
            + header_count * 3
            + literals.cost(&stats.literals)
            + distances.cost(&stats.distances)
            + stats.extra_bits
            + runs
                .iter()
                .map(|r| usize::from(header.code(usize::from(r.symbol)).bits + r.bits))
                .sum::<usize>();
        Self {
            literals,
            distances,
            header,
            literal_count,
            distance_count,
            header_count,
            runs,
            cost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deflate::Inflater;
    use irox_bits::BitsWrapper;
    use irox_tools::random::{Random, PRNG};

    #[test]
    fn costs_match_emission_at_every_bit_alignment() {
        let mut random = Random::new_seed(1951);
        let cases = [
            Vec::new(),
            b"hello hello hello".repeat(20),
            vec![0; 32000],
            (0..4000).map(|_| random.next_u8()).collect(),
        ];
        for data in cases {
            let tokens = tokenize(&data, CompressLevel::Default);
            let stats = Statistics::new(&tokens);
            let dynamic = Dynamic::new(&stats);
            for used in 0..8 {
                for kind in [BlockKind::Stored, BlockKind::Fixed, BlockKind::Dynamic] {
                    let mut enc = Deflater {
                        used,
                        ..Deflater::default()
                    };
                    let expected = match kind {
                        BlockKind::Stored => {
                            enc.stored(&data, false);
                            3 + (8 - (usize::from(used) + 3) % 8) % 8 + 32 + 8 * data.len()
                        }
                        BlockKind::Fixed => {
                            enc.compressed(&tokens, None, false);
                            stats.fixed_cost()
                        }
                        BlockKind::Dynamic => {
                            enc.compressed(&tokens, Some(&dynamic), false);
                            dynamic.cost
                        }
                    };
                    let actual = enc.output.len() * 8 + usize::from(enc.used) - usize::from(used);
                    assert_eq!(actual, expected, "block cost disagrees with emitted bits");
                    let chosen = choose_block(
                        used,
                        data.len(),
                        stats.fixed_cost(),
                        Some(dynamic.cost),
                        false,
                    );
                    if kind == chosen {
                        assert!(
                            actual <= stats.fixed_cost().min(dynamic.cost),
                            "did not choose smallest block"
                        );
                    }
                }
                for final_block in [false, true] {
                    let chosen = choose_block(
                        used,
                        data.len(),
                        stats.fixed_cost(),
                        Some(dynamic.cost),
                        final_block,
                    );
                    let stored = 3 + (8 - (usize::from(used) + 3) % 8) % 8 + 32 + 8 * data.len();
                    let fixed = padded_cost(used, stats.fixed_cost(), final_block);
                    let dyn_cost = padded_cost(used, dynamic.cost, final_block);
                    let selected = match chosen {
                        BlockKind::Stored => stored,
                        BlockKind::Fixed => fixed,
                        BlockKind::Dynamic => dyn_cost,
                    };
                    assert_eq!(
                        selected,
                        stored.min(fixed).min(dyn_cost),
                        "including final padding, selected block must be smallest"
                    );
                }
            }
        }
    }
    #[test]
    fn literal_only_dynamic_blocks_and_repeat_boundaries() {
        // Force dynamic emission to cover no-match distance trees, singleton
        // literals/EOB, sparse alphabets, and every literal, even when not cheapest.
        // Fibonacci frequencies force length limiting while staying within one
        // 32 KiB block. Literal-only tokens isolate the code builder from LZ77.
        let mut fib = vec![1usize, 2];
        // EOB supplies the other frequency-one leaf.
        for _ in 2..20 {
            fib.push(fib.iter().rev().take(2).sum());
        }
        let limited: Vec<_> = fib
            .iter()
            .enumerate()
            .flat_map(|(symbol, count)| core::iter::repeat_n(symbol as u8, *count))
            .collect();
        for data in [Vec::new(), vec![17; 140], (0..=255).collect(), limited] {
            let tokens: Vec<_> = data.iter().map(|v| Token::Literal(*v)).collect();
            let dynamic = Dynamic::new(&Statistics::new(&tokens));
            if data.len() > 20000 {
                assert!(
                    dynamic.literals.lengths.contains(&15),
                    "literal-only stream must exercise length limiting"
                );
            }
            let mut encoder = Deflater::default();
            encoder.compressed(&tokens, Some(&dynamic), true);
            encoder.align();
            let encoded: Vec<_> = encoder.output.into_iter().collect();
            let mut inflater = Inflater::new(BitsWrapper::Owned(encoded.as_slice())).to_bits();
            let mut decoded = Vec::new();
            while let Some(v) = inflater.next_u8().unwrap() {
                decoded.push(v);
            }
            assert_eq!(decoded, data, "literal-only dynamic stream must decode");
        }
        for value in [0, 5] {
            for count in [1, 2, 3, 4, 6, 7, 10, 11, 138, 139, 258, 318] {
                let mut result = Vec::new();
                for run in length_runs(&vec![value; count]) {
                    match run.symbol {
                        0..=15 => result.push(run.symbol),
                        16 => result.extend(core::iter::repeat_n(
                            *result.last().unwrap(),
                            usize::from(run.extra) + 3,
                        )),
                        17 => result.extend(core::iter::repeat_n(0, usize::from(run.extra) + 3)),
                        18 => result.extend(core::iter::repeat_n(0, usize::from(run.extra) + 11)),
                        _ => (),
                    }
                }
                assert_eq!(
                    result,
                    vec![value; count],
                    "code-length repeats must preserve lengths exactly"
                );
            }
        }
    }
    #[test]
    fn automatic_block_types() {
        let mut random = Random::new_seed(1951);
        let cases = [
            (b"hello".to_vec(), 1),
            (vec![0; 32000], 2),
            ((0..32768).map(|_| random.next_u8()).collect(), 0),
        ];
        for (data, expected) in cases {
            let mut enc = Deflater::default();
            enc.write_all_bytes(&data).unwrap();
            let encoded = enc.into_bytes().unwrap();
            assert_eq!(
                (encoded.first().copied().unwrap_or_default() >> 1) & 3,
                expected,
                "automatic selection must exercise stored, fixed, and dynamic"
            );
        }
    }
}
