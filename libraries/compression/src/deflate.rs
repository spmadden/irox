// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use alloc::vec::Vec;
use irox_bits::{Bits, BitsError, BitsErrorKind, BitsWrapper, Error};

static CODE_LENGTH_ORDER: &[usize] = &[
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];
static LENGTH_BASE: &[u16] = &[
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
static DISTANCE_BASE: &[u32] = &[
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum DeflateBlockType {
    Uncompressed,
    CompressedFixed,
    CompressedDynamic,
}
impl TryFrom<u8> for DeflateBlockType {
    type Error = BitsError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Ok(match value {
            0 => DeflateBlockType::Uncompressed,
            1 => DeflateBlockType::CompressedFixed,
            2 => DeflateBlockType::CompressedDynamic,
            _ => return Err(BitsErrorKind::InvalidInput.into()),
        })
    }
}
pub enum DeflateBlockCommand {
    Literal(u8),
    Copy { length: usize, distance: usize },
}
/// Whole-block compatibility adapter around [`StreamDecoder`]. Defaults are
/// finite; use [`Self::with_limits`] to select a policy. For bounded output
/// chunks independent of DEFLATE block size, use `StreamDecoder` directly.
pub struct Inflater<'a, T: Bits> {
    stream: BitsWrapper<'a, T>,
    decoder: Option<StreamDecoder>,
    format: DeflateFormat,
    limits: DecoderLimits,
    block: Vec<u8>,
    pending: Option<u8>,
    boundary: bool,
    failed: Option<BitsError>,
}
impl<'a, T: Bits> Inflater<'a, T> {
    /// Conservative fixed overhead charged before accumulating a block.
    pub const WORKING_MEMORY_BYTES: usize =
        StreamDecoder::WORKING_MEMORY_BYTES + core::mem::size_of::<Self>();
    pub fn new(stream: BitsWrapper<'a, T>) -> Self {
        Self::with_limits(stream, DeflateFormat::Raw, DecoderLimits::default())
    }
    pub fn new_zlib(stream: BitsWrapper<'a, T>) -> Self {
        Self::with_limits(stream, DeflateFormat::Zlib, DecoderLimits::default())
    }
    /// Decode one gzip member, leaving following members/bytes in the source.
    pub fn new_gzip(stream: BitsWrapper<'a, T>) -> Self {
        Self::with_limits(stream, DeflateFormat::Gzip, DecoderLimits::default())
    }
    /// Construction/working-memory failures are reported on the first read.
    pub fn with_limits(
        stream: BitsWrapper<'a, T>,
        format: DeflateFormat,
        limits: DecoderLimits,
    ) -> Self {
        Self {
            stream,
            decoder: None,
            format,
            limits,
            block: Vec::new(),
            pending: None,
            boundary: true,
            failed: None,
        }
    }
    pub fn total_in(&self) -> u64 {
        self.decoder.as_ref().map_or(0, StreamDecoder::total_in)
    }
    pub fn total_out(&self) -> u64 {
        self.decoder.as_ref().map_or(0, StreamDecoder::total_out)
    }
    pub fn is_finished(&self) -> bool {
        self.failed.is_none()
            && self
                .decoder
                .as_ref()
                .is_some_and(StreamDecoder::is_finished)
    }
    /// Recover the source. After successful completion its position is exactly
    /// after the stream/member, without consuming trailing container bytes.
    /// Before completion, a pending byte/partial compressed byte may be buffered.
    pub fn into_inner(self) -> BitsWrapper<'a, T> {
        self.stream
    }
    /// Return a complete block (possibly empty); only `None` ends the stream.
    /// The block is accumulated under the working-memory limit. `WouldBlock`
    /// and `Interrupted` preserve partial state for a subsequent call. Other
    /// errors are sticky. Final block output is returned after trailer validation.
    pub fn read_deflate_block(&mut self) -> Result<Option<&[u8]>, BitsError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        if self.is_finished() {
            return Ok(None);
        }
        if let Err(error) = self.read_block() {
            if !matches!(
                error.kind(),
                BitsErrorKind::WouldBlock | BitsErrorKind::Interrupted
            ) {
                self.failed = Some(error);
                self.block.clear();
            }
            return Err(error);
        }
        if self.boundary || self.is_finished() {
            Ok(Some(&self.block))
        } else {
            Ok(None)
        }
    }
    fn read_block(&mut self) -> Result<(), BitsError> {
        if self.decoder.is_none() {
            self.decoder =
                Some(StreamDecoder::new(self.format, self.limits).map_err(stream_bits_error)?);
        }
        if self.boundary {
            self.block.clear();
            self.boundary = false;
        }
        loop {
            let input = self.pending.as_slice();
            // Cap the next output slice before the decoder can write it. Also
            // reserve before decoding so allocation failures cannot lose output.
            let budget = self
                .limits
                .max_working_memory
                .saturating_sub(Self::WORKING_MEMORY_BYTES)
                / 2;
            let remaining = budget.saturating_sub(self.block.len());
            let mut output = [0u8; 1024];
            let capacity = remaining.min(output.len());
            let needed = self.block.len() + capacity;
            if needed > self.block.capacity() {
                // Geometric growth avoids quadratic copying. Charge twice the
                // capacity so reallocating may hold both old and new buffers.
                let target = needed
                    .max(self.block.capacity().saturating_mul(2))
                    .min(budget);
                self.block
                    .try_reserve_exact(target - self.block.len())
                    .map_err(|_| {
                        BitsError::new(
                            BitsErrorKind::OutOfMemory,
                            "inflater block allocation failed",
                        )
                    })?;
            }
            let Some(decoder) = self.decoder.as_mut() else {
                return Err(BitsErrorKind::InvalidData.into());
            };
            let progress = decoder
                .process(
                    input,
                    output
                        .get_mut(..capacity)
                        .ok_or(BitsErrorKind::InvalidData)?,
                    false,
                )
                .map_err(stream_bits_error)?;
            if progress.consumed > 0 {
                self.pending = None;
            }
            self.block.extend(output.iter().take(progress.produced));
            match progress.status {
                StreamStatus::Finished => return Ok(()),
                StreamStatus::BlockEnd => {
                    self.boundary = true;
                    return Ok(());
                }
                StreamStatus::NeedsOutput if capacity == 0 => {
                    return Err(BitsError::new(
                        BitsErrorKind::OutOfMemory,
                        "inflater block exceeds working-memory limit",
                    ))
                }
                StreamStatus::NeedsOutput => (),
                StreamStatus::NeedsInput => {
                    self.pending = self.stream.next_u8()?;
                    if self.pending.is_none() {
                        let Some(decoder) = self.decoder.as_mut() else {
                            return Err(BitsErrorKind::InvalidData.into());
                        };
                        let _ = decoder
                            .process(&[], &mut [], true)
                            .map_err(stream_bits_error)?;
                        return Err(BitsErrorKind::UnexpectedEof.into());
                    }
                }
            }
        }
    }
    #[must_use]
    pub fn to_bits(self) -> InflaterBits<'a, T> {
        InflaterBits {
            inf: self,
            position: 0,
            load: true,
        }
    }
}

pub struct InflaterBits<'a, T: Bits> {
    inf: Inflater<'a, T>,
    position: usize,
    load: bool,
}
impl<T: Bits> Bits for InflaterBits<'_, T> {
    fn next_u8(&mut self) -> Result<Option<u8>, Error> {
        loop {
            if self.load {
                if self.inf.read_deflate_block()?.is_none() {
                    return Ok(None);
                }
                self.load = false;
                self.position = 0;
            }
            if let Some(byte) = self.inf.block.get(self.position).copied() {
                self.position += 1;
                return Ok(Some(byte));
            }
            self.load = true;
        }
    }
}
impl<'a, T: Bits> InflaterBits<'a, T> {
    pub fn is_finished(&self) -> bool {
        self.position == self.inf.block.len() && self.inf.is_finished()
    }
    pub fn total_in(&self) -> u64 {
        self.inf.total_in()
    }
    pub fn total_out(&self) -> u64 {
        self.inf.total_out()
    }
    pub fn into_inner(self) -> BitsWrapper<'a, T> {
        self.inf.into_inner()
    }
}
fn stream_bits_error(error: StreamError) -> BitsError {
    let (kind, message) = match error.kind {
        StreamErrorKind::UnexpectedEof => {
            (BitsErrorKind::UnexpectedEof, "truncated DEFLATE stream")
        }
        StreamErrorKind::UnsupportedDictionary => (
            BitsErrorKind::Unsupported,
            "preset dictionary is unsupported",
        ),
        StreamErrorKind::AllocationFailure => {
            (BitsErrorKind::OutOfMemory, "DEFLATE allocation failed")
        }
        StreamErrorKind::WorkingMemoryLimit => {
            (BitsErrorKind::OutOfMemory, "DEFLATE working-memory limit")
        }
        StreamErrorKind::InputLimit => (BitsErrorKind::InvalidData, "DEFLATE input limit"),
        StreamErrorKind::OutputLimit => (BitsErrorKind::InvalidData, "DEFLATE output limit"),
        StreamErrorKind::HeaderLimit => (BitsErrorKind::InvalidData, "DEFLATE header limit"),
        StreamErrorKind::BlockLimit => (BitsErrorKind::InvalidData, "DEFLATE block limit"),
        _ => (BitsErrorKind::InvalidData, "invalid DEFLATE stream"),
    };
    BitsError::new(kind, message)
}

#[repr(u8)]
#[derive(Default, Debug, Copy, Clone, Eq, PartialEq)]
pub enum CompressLevel {
    None = 0,
    BestSpeed = 1,
    #[default]
    Default = 6,
    BestCompression = 9,
    UberCompression = 10,
}
mod encoder;
mod huffman;
mod stream;
pub use encoder::{DeflateFormat, Deflater, DeflaterBuilder};
pub use stream::{
    DecoderLimits, StreamDecoder, StreamEncoder, StreamError, StreamErrorKind, StreamProgress,
    StreamStatus,
};
#[cfg(test)]
mod tests {
    #[cfg(feature = "std")]
    use crate::deflate::Inflater;
    #[cfg(feature = "std")]
    use irox_bits::{BitsError, BitsWrapper, SharedCountingBits};
    #[cfg(feature = "std")]
    use irox_tools::hash::SHA1;
    #[cfg(feature = "std")]
    use irox_tools::{assert_eq_hex_slice, hex};
    // 6f3edd9512fe21e1aaa4e5691f00894a364612e4
    #[test]
    #[cfg(feature = "std")]
    pub fn test_inflate1() -> Result<(), BitsError> {
        let file = std::fs::File::open("doc/td2.zlib")?;
        let file = std::io::BufReader::new(file);
        let file = SharedCountingBits::new(BitsWrapper::Owned(file));
        let mut inf = Inflater::new_zlib(BitsWrapper::Owned(file));
        let mut hash = SHA1::default();
        while let Some(h) = inf.read_deflate_block()? {
            hash.write(h);
        }
        let hash = hash.finish();
        assert_eq_hex_slice!(hash, hex!("f540774a4dc9e45e5221a80a3bfa621ef4ffb9b6"));
        Ok(())
    }

    #[test]
    #[cfg(feature = "std")]
    pub fn test_inflate2() -> Result<(), BitsError> {
        let file = std::fs::File::open("doc/big.zlib")?;
        let file = std::io::BufReader::new(file);
        let file = SharedCountingBits::new(BitsWrapper::Owned(file));
        let mut inf = Inflater::new_zlib(BitsWrapper::Owned(file));
        let mut hash = SHA1::default();
        while let Some(h) = inf.read_deflate_block()? {
            hash.write(h);
        }
        let hash = hash.finish();
        assert_eq_hex_slice!(hash, hex!("6f3edd9512fe21e1aaa4e5691f00894a364612e4"));
        Ok(())
    }
}
