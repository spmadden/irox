// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

//!
//! PE File Format
//!

#![forbid(unsafe_code)]
#![warn(clippy::alloc_instead_of_core)]
#![warn(clippy::std_instead_of_alloc)]
#![warn(clippy::std_instead_of_core)]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub use crate::sections::*;
use irox_bits::{Bits, BitsErrorKind, Error, MutBits, Seek, SeekFrom, SeekRead};
use irox_structs::Struct;
use irox_tools::hash::Hasher;
use std::fs::File;

mod sections;

#[cfg(feature = "authenticode")]
pub mod authenticode;

#[derive(Debug, Clone)]
pub struct PEFile {
    pub pe_header: u32,
    pub coff_header: COFFHeader,
    pub optional_header: Option<OptionalHeader>,
    pub sections: Vec<SectionHeader>,
}
impl PEFile {
    pub fn write_to<T: MutBits>(&self, _out: &mut T) -> Result<(), Error> {
        todo!()
    }

    pub fn parse_from<T: Bits + Seek>(input: &mut T) -> Result<Self, Error> {
        if input.read_le_u16()? != u16::from_le_bytes(*b"MZ") {
            return Err(invalid("Missing DOS signature"));
        }
        input.seek(SeekFrom::Current(0x3c - 2))?;
        let offset = input.read_le_u32()?;
        if offset < 0x40 {
            return Err(invalid("Invalid PE header offset"));
        }
        input.seek(SeekFrom::Current(i64::from(offset) - 0x40))?;
        let pe_header = input.read_le_u32()?;
        if pe_header != 0x4550 {
            return Err(invalid("Missing PE signature"));
        }
        let coff_header = COFFHeader::parse_from(input)?;
        if !(1..=96).contains(&coff_header.number_of_sections) {
            return Err(invalid("Invalid number of PE sections"));
        }
        let optional_header = if coff_header.size_of_optional_header > 0 {
            let orh = OptionalHeaderReader {
                size_of_optional_header: coff_header.size_of_optional_header,
            };
            let opt_header = orh.parse_from(input)?;

            Some(opt_header)
        } else {
            None
        };
        let mut sections = Vec::new();
        for _ in 0..coff_header.number_of_sections {
            sections.push(SectionHeader::parse_from(input)?);
        }
        Ok(PEFile {
            pe_header,
            coff_header,
            optional_header,
            sections,
        })
    }
}

fn invalid(message: &'static str) -> Error {
    Error::new(BitsErrorKind::FormatError, message)
}

impl PEFile {
    fn certificate_layout(&self) -> Result<(u64, u64, u64, DataDirectory), Error> {
        let (headers, tables, count, checksum_delta) = match &self.optional_header {
            Some(OptionalHeader::OptionalPE32Header(h)) => (
                h.size_of_headers,
                &h.data_directories,
                h.number_of_rva_and_sizes,
                64,
            ),
            Some(OptionalHeader::OptionalPEPlusHeader(h)) => (
                h.size_of_headers,
                &h.data_directories,
                h.number_of_rva_and_sizes,
                80,
            ),
            None => return Err(invalid("Missing optional header")),
        };
        if count != 16 {
            return Err(invalid("Unsupported PE data directory count"));
        }
        let directory = tables.offsets.certificate_table;
        let checksum = directory
            .checked_sub(checksum_delta)
            .ok_or_else(|| invalid("Invalid checksum offset"))?;
        Ok((
            u64::from(headers),
            checksum,
            directory,
            tables.certificate_table,
        ))
    }
}

/// Read an already-sized PE range. A zero-byte read here indicates a truncated
/// image; verification must finish even when the input cannot provide the
/// remaining bytes. The shared [`SeekRead::seek_read_all`] supports growing files.
fn read_pe_exact<T: SeekRead>(
    reader: &mut T,
    mut out: &mut [u8],
    offset: u64,
) -> Result<(), Error> {
    let length = out.len();
    if offset
        .checked_add(length.saturating_sub(1) as u64)
        .is_none()
    {
        return Err(invalid("PE read range exceeds the addressable offset"));
    }
    while !out.is_empty() {
        let position = offset + (length - out.len()) as u64;
        let read = reader.seek_read(out, position)?;
        if read == 0 {
            return Err(BitsErrorKind::UnexpectedEof.into());
        }
        out = out.get_mut(read..).ok_or(BitsErrorKind::InvalidData)?;
    }
    Ok(())
}

/// Hash an unsigned PE or a PE with one certificate table at EOF. On-disk
/// sections must be contiguous in either case.
/// Include all bytes, including a signed overlay, except the checksum, security
/// directory entry, and certificate table excluded by Authenticode.
pub fn load_authenticode_hash(f: &mut File, pe: &PEFile, hasher: &mut Hasher) -> Result<(), Error> {
    let (headers, checksum, directory, table) = pe.certificate_layout()?;
    let len = f.metadata()?.len();
    let image_end = match (u64::from(table.virtual_address), table.size) {
        (0, 0) => len,
        (offset, size) if size >= 8 && offset % 8 == 0 && offset + u64::from(size) == len => offset,
        _ => return Err(invalid("Invalid PE certificate table extent")),
    };
    // 96 bytes from the security-directory entry to the end of 16 directories.
    let section_end = (pe.sections.len() as u64)
        .checked_mul(40)
        .and_then(|value| value.checked_add(96))
        .and_then(|value| value.checked_add(directory))
        .ok_or_else(|| invalid("Invalid PE section table extent"))?;
    if !(section_end..=image_end).contains(&headers) {
        return Err(invalid("Invalid PE header extent"));
    }

    let mut sections: Vec<_> = pe
        .sections
        .iter()
        .filter(|s| s.size_of_raw_data != 0)
        .collect();
    sections.sort_unstable_by_key(|s| s.pointer_to_raw_data);
    let mut end = headers;
    for section in sections {
        if u64::from(section.pointer_to_raw_data) != end {
            return Err(invalid("Overlapping or noncontiguous PE sections"));
        }
        end += u64::from(section.size_of_raw_data);
        if end > image_end {
            return Err(invalid("Section overlaps PE certificate table"));
        }
    }

    let mut buffer = [0u8; 8192];
    for (start, end) in [
        (0, checksum),
        (checksum + 4, directory),
        (directory + 8, image_end),
    ] {
        let mut offset = start;
        while offset < end {
            let count = (end - offset).min(buffer.len() as u64) as usize;
            let chunk = buffer
                .get_mut(..count)
                .ok_or_else(|| invalid("Invalid hash buffer size"))?;
            read_pe_exact(f, chunk, offset)?;
            hasher.write_all_bytes(chunk)?;
            offset += count as u64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod read_tests {
    use super::*;

    struct Fragmented<'a> {
        reads: &'a [(u64, &'a [u8])],
    }

    impl SeekRead for Fragmented<'_> {
        fn seek_read(&mut self, out: &mut [u8], offset: u64) -> Result<usize, Error> {
            let Some(((expected, bytes), next)) = self.reads.split_first() else {
                return BitsErrorKind::InvalidInput.err("Unexpected extra read");
            };
            if offset != *expected {
                return BitsErrorKind::InvalidInput.err("Unexpected read offset");
            }
            self.reads = next;
            out.get_mut(..bytes.len())
                .ok_or(BitsErrorKind::InvalidInput)?
                .copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    #[test]
    fn reads_fragments_at_consumed_offsets() {
        let mut reader = Fragmented {
            reads: &[(42, b"ab"), (44, b"c"), (45, b"def")],
        };
        let mut output = [0; 6];
        read_pe_exact(&mut reader, &mut output, 42).unwrap();
        assert_eq!(&output, b"abcdef");
        assert!(
            reader.reads.is_empty(),
            "all fragments should have been consumed"
        );
    }

    #[test]
    fn eof_after_a_short_read_preserves_the_prefix() {
        let mut reader = Fragmented {
            reads: &[(7, b"ab"), (9, b"")],
        };
        let mut output = [0; 4];
        let error = read_pe_exact(&mut reader, &mut output, 7).unwrap_err();
        assert_eq!(error.kind(), BitsErrorKind::UnexpectedEof);
        assert_eq!(&output, b"ab\0\0");
    }

    #[test]
    fn last_offset_is_addressable_and_ranges_cannot_wrap() {
        let mut reader = Fragmented {
            reads: &[(u64::MAX, b"z")],
        };
        read_pe_exact(&mut reader, &mut [], u64::MAX).unwrap();
        assert_eq!(
            read_pe_exact(&mut reader, &mut [0; 2], u64::MAX)
                .unwrap_err()
                .kind(),
            BitsErrorKind::FormatError
        );
        let mut output = [0];
        read_pe_exact(&mut reader, &mut output, u64::MAX).unwrap();
        assert_eq!(&output, b"z");
    }

    #[test]
    fn rejects_overreported_byte_count() {
        struct Overreport;
        impl SeekRead for Overreport {
            fn seek_read(&mut self, out: &mut [u8], _: u64) -> Result<usize, Error> {
                Ok(out.len() + 1)
            }
        }
        assert_eq!(
            read_pe_exact(&mut Overreport, &mut [0], 0)
                .unwrap_err()
                .kind(),
            BitsErrorKind::InvalidData
        );
    }
}
