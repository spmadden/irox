// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

#[cfg(test)]
mod tests {
    use irox_bits::{Bits, BitsError, BitsWrapper, MutBits};
    use irox_compression::deflate::{
        CompressLevel, DeflateFormat, Deflater, DeflaterBuilder, Inflater,
    };

    const PLAIN: &[u8] = include_bytes!("fixtures/plain.bin");
    fn decode(data: &[u8], format: DeflateFormat) -> Result<Vec<u8>, BitsError> {
        let wrap = BitsWrapper::Owned(data);
        let mut inflater = match format {
            DeflateFormat::Raw => Inflater::new(wrap),
            DeflateFormat::Zlib => Inflater::new_zlib(wrap),
            DeflateFormat::Gzip => Inflater::new_gzip(wrap),
        }
        .to_bits();
        let mut output = Vec::new();
        while let Some(byte) = inflater.next_u8()? {
            output.push(byte);
        }
        Ok(output)
    }
    #[test]
    fn independent_fixtures() {
        for data in [
            include_bytes!("fixtures/dynamic.deflate").as_slice(),
            include_bytes!("fixtures/fixed.deflate").as_slice(),
            include_bytes!("fixtures/stored.deflate").as_slice(),
            include_bytes!("fixtures/mixed.deflate").as_slice(),
        ] {
            assert_eq!(decode(data, DeflateFormat::Raw).unwrap(), PLAIN);
        }
        assert_eq!(
            decode(include_bytes!("fixtures/plain.zlib"), DeflateFormat::Zlib).unwrap(),
            PLAIN
        );
        assert_eq!(
            decode(include_bytes!("fixtures/plain.gz"), DeflateFormat::Gzip).unwrap(),
            PLAIN
        );
    }
    #[test]
    fn reference_edge_cases() {
        assert_eq!(
            decode(
                include_bytes!("fixtures/repeat-boundary.deflate"),
                DeflateFormat::Raw
            )
            .unwrap(),
            b""
        );
        let history: Vec<u8> = (0..=255).cycle().take(32768).collect();
        let mut expected = history.clone();
        expected.extend(history.iter().take(258));
        expected.extend(core::iter::repeat_n(1, 258));
        assert_eq!(
            decode(
                include_bytes!("fixtures/distance-window.deflate"),
                DeflateFormat::Raw
            )
            .unwrap(),
            expected
        );
        assert_eq!(
            decode(include_bytes!("fixtures/optional.gz"), DeflateFormat::Gzip).unwrap(),
            PLAIN
        );
    }
    #[test]
    fn encode_levels_formats_and_boundaries() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            for level in [
                CompressLevel::None,
                CompressLevel::BestSpeed,
                CompressLevel::Default,
                CompressLevel::BestCompression,
                CompressLevel::UberCompression,
            ] {
                for size in [0, 1, 257, 258, 32767, 32768, 32769, PLAIN.len()] {
                    let input = PLAIN.get(..size).unwrap_or_default();
                    let mut encoder = DeflaterBuilder::default()
                        .set_format(format)
                        .set_compression_level(level)
                        .build();
                    encoder.write_all_bytes(input).unwrap();
                    let encoded = encoder.into_bytes().unwrap();
                    assert_eq!(decode(&encoded, format).unwrap(), input);
                    if size == PLAIN.len() && level != CompressLevel::None {
                        assert!(encoded.len() < size / 4, "repetitive input should compress");
                    }
                }
            }
        }
    }
    #[test]
    fn flush_drain_finish_and_empty_blocks() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            let mut encoder = Deflater::new(format);
            let mut encoded = Vec::new();
            for input in [b"".as_slice(), b"hello", b"", b"hello hello"] {
                encoder.write_all_bytes(input).unwrap();
                MutBits::flush(&mut encoder).unwrap();
                while let Some(byte) = encoder.next_u8().unwrap() {
                    encoded.push(byte);
                }
            }
            encoder.finish().unwrap();
            encoder.finish().unwrap();
            assert!(
                encoder.write_u8(1).is_err(),
                "writes after finish must fail"
            );
            while let Some(byte) = encoder.next_u8().unwrap() {
                encoded.push(byte);
            }
            assert_eq!(decode(&encoded, format).unwrap(), b"hellohello hello");
        }
    }
    #[test]
    fn malformed_streams() {
        // Reserved block type, invalid LEN/NLEN, and backreference without history.
        for raw in [
            b"\x07".as_slice(),
            b"\x01\x01\x00\x00\x00A",
            b"\x03\x02\x00",
        ] {
            assert!(
                decode(raw, DeflateFormat::Raw).is_err(),
                "malformed stream accepted"
            );
        }
        for (data, format) in [
            (
                include_bytes!("fixtures/plain.zlib").as_slice(),
                DeflateFormat::Zlib,
            ),
            (
                include_bytes!("fixtures/plain.gz").as_slice(),
                DeflateFormat::Gzip,
            ),
        ] {
            for size in [0, 1, 2, 10, data.len() / 2, data.len() - 1] {
                assert!(
                    decode(data.get(..size).unwrap_or_default(), format).is_err(),
                    "truncation accepted"
                );
            }
            let mut corrupt = data.to_vec();
            *corrupt.last_mut().unwrap() ^= 1;
            assert!(
                decode(&corrupt, format).is_err(),
                "corrupt checksum/size accepted"
            );
        }
        for header in [[0x78, 0x00], [0x88, 0x1c], [0x78, 0x20]] {
            assert!(
                decode(&header, DeflateFormat::Zlib).is_err(),
                "invalid header accepted"
            );
        }
    }
    #[test]
    fn dynamic_blocks_across_sync_flush() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            let mut encoder = Deflater::new(format);
            let mut expected = Vec::new();
            let mut encoded = Vec::new();
            for input in [vec![0; 32000], PLAIN.to_vec(), vec![3; 32769], Vec::new()] {
                expected.extend_from_slice(&input);
                encoder.write_all_bytes(&input).unwrap();
                encoder.flush().unwrap();
                while let Some(byte) = encoder.next_u8().unwrap() {
                    encoded.push(byte);
                }
            }
            encoded.extend(encoder.into_bytes().unwrap());
            assert_eq!(decode(&encoded, format).unwrap(), expected);
        }
    }
    #[test]
    fn known_empty_encodings() {
        assert_eq!(
            Deflater::new(DeflateFormat::Raw).into_bytes().unwrap(),
            [3, 0]
        );
        assert_eq!(
            Deflater::new(DeflateFormat::Zlib).into_bytes().unwrap(),
            [0x78, 1, 3, 0, 0, 0, 0, 1]
        );
    }
}
