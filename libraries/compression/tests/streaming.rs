// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

#[cfg(test)]
mod tests {
    use irox_bits::{Bits, BitsError, BitsErrorKind, BitsWrapper, MutBits};
    use irox_compression::deflate::{
        CompressLevel, DecoderLimits, DeflateFormat, Deflater, DeflaterBuilder, Inflater,
        StreamDecoder, StreamEncoder, StreamErrorKind, StreamStatus,
    };
    use irox_tools::random::{Random, PRNG};

    fn encode(data: &[u8], format: DeflateFormat) -> Vec<u8> {
        let mut encoder = Deflater::new(format);
        encoder.write_all_bytes(data).unwrap();
        encoder.into_bytes().unwrap()
    }
    fn decode(
        data: &[u8],
        format: DeflateFormat,
        limits: DecoderLimits,
        input_chunk: usize,
        output_chunk: usize,
    ) -> (Vec<u8>, usize) {
        let mut decoder = StreamDecoder::new(format, limits).unwrap();
        let (mut input, mut result) = (0, Vec::new());
        for _ in 0..10_000_000 {
            let end = data.len().min(input + input_chunk);
            let mut output = vec![0xa5; output_chunk];
            let progress = decoder
                .process(
                    data.get(input..end).unwrap_or_default(),
                    &mut output,
                    end == data.len(),
                )
                .unwrap();
            assert!(
                progress.consumed <= end - input && progress.produced <= output.len(),
                "progress must stay in bounds"
            );
            input += progress.consumed;
            result.extend(output.iter().take(progress.produced));
            assert!(
                output.iter().skip(progress.produced).all(|b| *b == 0xa5),
                "unreported output must remain untouched"
            );
            assert_eq!(decoder.total_in(), input as u64);
            assert_eq!(decoder.total_out(), result.len() as u64);
            if progress.status == StreamStatus::Finished {
                assert!(decoder.is_finished(), "finished status must agree");
                let again = decoder.process(b"trailing", &mut [], true).unwrap();
                assert_eq!(
                    (again.consumed, again.produced, again.status),
                    (0, 0, StreamStatus::Finished)
                );
                return (result, input);
            }
        }
        assert!(decoder.is_finished(), "decoder did not terminate");
        (result, input)
    }
    #[test]
    fn one_byte_fragmentation_all_reference_paths() {
        let plain = include_bytes!("fixtures/plain.bin");
        for (data, format) in [
            (
                include_bytes!("fixtures/stored.deflate").as_slice(),
                DeflateFormat::Raw,
            ),
            (
                include_bytes!("fixtures/fixed.deflate").as_slice(),
                DeflateFormat::Raw,
            ),
            (
                include_bytes!("fixtures/dynamic.deflate").as_slice(),
                DeflateFormat::Raw,
            ),
            (
                include_bytes!("fixtures/mixed.deflate").as_slice(),
                DeflateFormat::Raw,
            ),
            (
                include_bytes!("fixtures/plain.zlib").as_slice(),
                DeflateFormat::Zlib,
            ),
            (
                include_bytes!("fixtures/plain.gz").as_slice(),
                DeflateFormat::Gzip,
            ),
            (
                include_bytes!("fixtures/optional.gz").as_slice(),
                DeflateFormat::Gzip,
            ),
        ] {
            let (out, consumed) = decode(data, format, DecoderLimits::default(), 1, 1);
            assert_eq!(out, plain);
            assert_eq!(consumed, data.len());
        }
        for data in [
            include_bytes!("fixtures/repeat-boundary.deflate").as_slice(),
            include_bytes!("fixtures/distance-window.deflate").as_slice(),
        ] {
            let mut inf = Inflater::new(BitsWrapper::Owned(data)).to_bits();
            let mut expected = Vec::new();
            while let Some(byte) = inf.next_u8().unwrap() {
                expected.push(byte);
            }
            assert_eq!(
                decode(data, DeflateFormat::Raw, DecoderLimits::default(), 1, 1).0,
                expected
            );
        }
    }
    #[test]
    fn empty_distance_alphabet_without_matches() {
        // Hand-assembled dynamic EOB-only block, independently checked by zlib.
        // Literal symbol 256 has length 1; the sole distance length is zero.
        let data: &[u8] = &[5, 192, 129, 8, 0, 0, 0, 0, 32, 127, 235, 3];
        let (output, consumed) = decode(data, DeflateFormat::Raw, DecoderLimits::default(), 1, 1);
        assert!(output.is_empty(), "EOB-only stream has no data");
        assert_eq!(consumed, data.len());
    }
    #[test]
    fn bounded_encoder_backpressure_and_finish() {
        let mut rng = Random::new_seed(1951);
        let data: Vec<_> = (0..70000).map(|_| rng.next_u8()).collect();
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            for level in [
                CompressLevel::None,
                CompressLevel::BestSpeed,
                CompressLevel::Default,
                CompressLevel::BestCompression,
                CompressLevel::UberCompression,
            ] {
                let mut encoder = StreamEncoder::new(format, level);
                let initial = encoder.process(&[], &mut [], false).unwrap();
                assert_eq!(initial.status, StreamStatus::NeedsInput);
                let blocked = encoder.process(&data, &mut [], true).unwrap();
                assert_eq!(blocked.status, StreamStatus::NeedsOutput);
                assert!(
                    blocked.consumed <= 32768,
                    "must stop after one block is queued"
                );
                let mut pos = blocked.consumed;
                let mut encoded = Vec::new();
                for _ in 0..100000 {
                    let mut out = [0; 3];
                    let step = encoder
                        .process(data.get(pos..).unwrap_or_default(), &mut out, true)
                        .unwrap();
                    pos += step.consumed;
                    encoded.extend(out.iter().take(step.produced));
                    if step.status == StreamStatus::Finished {
                        break;
                    }
                }
                assert_eq!(pos, data.len());
                assert!(encoder.is_finished(), "encoder must finish");
                assert_eq!(encoder.total_in(), data.len() as u64);
                assert_eq!(encoder.total_out(), encoded.len() as u64);
                assert_eq!(
                    decode(&encoded, format, DecoderLimits::default(), 7, 97).0,
                    data
                );
                let mut reference = DeflaterBuilder::default()
                    .set_format(format)
                    .set_compression_level(level)
                    .build();
                reference.write_all_bytes(&data).unwrap();
                assert_eq!(
                    encoded,
                    reference.into_bytes().unwrap(),
                    "backpressure must preserve the encoded representation"
                );
                let repeat = encoder.process(&[], &mut [], true).unwrap();
                assert_eq!(repeat.status, StreamStatus::Finished);
                let error = encoder.process(b"x", &mut [0; 8], true).unwrap_err();
                assert_eq!(error.kind, StreamErrorKind::InvalidState);
                assert_eq!((error.consumed, error.produced), (0, 0));
                assert_eq!(
                    encoder.process(&[], &mut [], true).unwrap_err().kind,
                    error.kind
                );
            }
        }
    }
    #[test]
    fn temporary_empty_buffers_and_sync_flush() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            let data = b"hello hello hello".repeat(100);
            let mut encoder = StreamEncoder::new(format, CompressLevel::Default);
            assert_eq!(
                encoder.process(&data, &mut [], false).unwrap().status,
                StreamStatus::NeedsInput
            );
            assert!(encoder.sync_flush().unwrap(), "first sync accepted");
            assert!(
                !encoder.sync_flush().unwrap(),
                "pending output must block repeated flush"
            );
            let mut encoded = Vec::new();
            loop {
                let mut out = [0; 1];
                let p = encoder.process(&[], &mut out, false).unwrap();
                encoded.extend(out.iter().take(p.produced));
                if p.status == StreamStatus::NeedsInput {
                    break;
                }
            }
            loop {
                let mut out = [0; 1];
                let p = encoder.process(&[], &mut out, true).unwrap();
                encoded.extend(out.iter().take(p.produced));
                if p.status == StreamStatus::Finished {
                    break;
                }
            }
            assert_eq!(
                decode(&encoded, format, DecoderLimits::default(), 1, 1).0,
                data
            );
            assert!(
                encoder.sync_flush().is_err(),
                "flush after finish must fail"
            );
            let mut decoder = StreamDecoder::new(format, DecoderLimits::default()).unwrap();
            assert_eq!(
                decoder.process(&[], &mut [], false).unwrap().status,
                StreamStatus::NeedsInput
            );
            let p = decoder.process(&encoded, &mut [], true).unwrap();
            assert_eq!(p.status, StreamStatus::NeedsOutput);
            assert_eq!(p.produced, 0);
            let mut position = p.consumed;
            let mut decoded = Vec::<u8>::new();
            loop {
                let mut out = [0; 1];
                let p = decoder
                    .process(encoded.get(position..).unwrap_or_default(), &mut out, true)
                    .unwrap();
                position += p.consumed;
                decoded.extend(out.iter().take(p.produced));
                if p.status == StreamStatus::Finished {
                    break;
                }
            }
            assert_eq!(
                decoded, data,
                "resuming from an empty output buffer must preserve state"
            );
        }
    }
    #[test]
    fn limits_and_errors_are_terminal_and_account_for_prefixes() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            let data = vec![0; 10000];
            let encoded = encode(&data, format);
            let exact = DecoderLimits {
                max_input_bytes: encoded.len() as u64,
                max_output_bytes: data.len() as u64,
                ..DecoderLimits::default()
            };
            assert_eq!(decode(&encoded, format, exact, 1, 13).0, data);
            for (limits, kind) in [
                (
                    DecoderLimits {
                        max_output_bytes: 10,
                        ..DecoderLimits::default()
                    },
                    StreamErrorKind::OutputLimit,
                ),
                (
                    DecoderLimits {
                        max_input_bytes: encoded.len() as u64 - 1,
                        ..DecoderLimits::default()
                    },
                    StreamErrorKind::InputLimit,
                ),
                (
                    DecoderLimits {
                        max_blocks: 0,
                        ..DecoderLimits::default()
                    },
                    StreamErrorKind::BlockLimit,
                ),
            ] {
                let mut d = StreamDecoder::new(format, limits).unwrap();
                let mut pos = 0;
                let mut total = 0;
                loop {
                    let mut out = [0xcc; 17];
                    match d.process(encoded.get(pos..).unwrap_or_default(), &mut out, true) {
                        Ok(p) => {
                            pos += p.consumed;
                            total += p.produced;
                        }
                        Err(e) => {
                            assert_eq!(e.kind, kind);
                            pos += e.consumed;
                            total += e.produced;
                            assert_eq!(e.total_in, pos as u64);
                            assert_eq!(e.total_out, total as u64);
                            assert!(
                                e.total_in <= limits.max_input_bytes
                                    && e.total_out <= limits.max_output_bytes,
                                "limits must never be exceeded"
                            );
                            assert!(
                                out.iter().skip(e.produced).all(|v| *v == 0xcc),
                                "failed calls must report output prefix"
                            );
                            let again = d.process(&encoded, &mut out, false).unwrap_err();
                            assert_eq!((again.kind, again.consumed, again.produced), (kind, 0, 0));
                            assert!(!d.is_finished(), "error is never successful completion");
                            break;
                        }
                    }
                }
            }
        }
        let min = StreamDecoder::WORKING_MEMORY_BYTES;
        let error = StreamDecoder::new(
            DeflateFormat::Raw,
            DecoderLimits {
                max_working_memory: min - 1,
                ..DecoderLimits::default()
            },
        )
        .err()
        .unwrap();
        assert_eq!(error.kind, StreamErrorKind::WorkingMemoryLimit);
        assert_eq!(
            decode(
                &[3, 0],
                DeflateFormat::Raw,
                DecoderLimits {
                    max_output_bytes: 0,
                    max_header_bytes: 0,
                    max_working_memory: min,
                    ..DecoderLimits::default()
                },
                1,
                1
            )
            .0,
            b""
        );
    }
    #[test]
    fn bounded_headers_blocks_and_legacy_block_storage() {
        let optional = include_bytes!("fixtures/optional.gz");
        assert_eq!(
            decode(
                optional,
                DeflateFormat::Gzip,
                DecoderLimits {
                    max_header_bytes: 30,
                    ..DecoderLimits::default()
                },
                1,
                1024
            )
            .0,
            include_bytes!("fixtures/plain.bin")
        );
        let mut d = StreamDecoder::new(
            DeflateFormat::Gzip,
            DecoderLimits {
                max_header_bytes: 29,
                ..DecoderLimits::default()
            },
        )
        .unwrap();
        assert_eq!(
            d.process(optional, &mut [0; 64], true).unwrap_err().kind,
            StreamErrorKind::HeaderLimit
        );
        let mut header = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 255];
        header.extend([b'x'; 100]);
        let mut d = StreamDecoder::new(
            DeflateFormat::Gzip,
            DecoderLimits {
                max_header_bytes: 16,
                ..DecoderLimits::default()
            },
        )
        .unwrap();
        let e = d.process(&header, &mut [], false).unwrap_err();
        assert_eq!(e.kind, StreamErrorKind::HeaderLimit);
        assert_eq!(e.consumed, 16);
        let many = [0, 0, 0, 255, 255, 0, 0, 0, 255, 255, 3, 0];
        let mut d = StreamDecoder::new(
            DeflateFormat::Raw,
            DecoderLimits {
                max_blocks: 2,
                ..DecoderLimits::default()
            },
        )
        .unwrap();
        let mut pos = 0;
        for _ in 0..2 {
            let p = d
                .process(many.get(pos..).unwrap_or_default(), &mut [], true)
                .unwrap();
            pos += p.consumed;
            assert_eq!(p.status, StreamStatus::BlockEnd);
        }
        assert_eq!(
            d.process(many.get(pos..).unwrap_or_default(), &mut [], true)
                .unwrap_err()
                .kind,
            StreamErrorKind::BlockLimit
        );
        let encoded = encode(&vec![0; 100000], DeflateFormat::Zlib);
        let mut inf = Inflater::with_limits(
            BitsWrapper::Owned(encoded.as_slice()),
            DeflateFormat::Zlib,
            DecoderLimits {
                max_working_memory: Inflater::<&[u8]>::WORKING_MEMORY_BYTES + 32,
                ..DecoderLimits::default()
            },
        );
        let e = inf.read_deflate_block().unwrap_err();
        assert_eq!(e.kind(), BitsErrorKind::OutOfMemory);
        assert_eq!(inf.read_deflate_block().unwrap_err(), e);
        // The chunk API needs no whole-block allocation for this same stream.
        assert_eq!(
            decode(
                &encoded,
                DeflateFormat::Zlib,
                DecoderLimits {
                    max_working_memory: StreamDecoder::WORKING_MEMORY_BYTES,
                    ..DecoderLimits::default()
                },
                4096,
                17
            )
            .0
            .len(),
            100000
        );
    }
    #[test]
    fn eof_checksum_and_trailing_data() {
        for format in [DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip] {
            let data = b"test data and a small checksum";
            let encoded = encode(data, format);
            for cut in 0..encoded.len() {
                let mut d = StreamDecoder::new(format, DecoderLimits::default()).unwrap();
                let mut pos = 0;
                loop {
                    match d.process(encoded.get(pos..cut).unwrap_or_default(), &mut [0; 3], true) {
                        Err(e) => {
                            assert_eq!(e.kind, StreamErrorKind::UnexpectedEof);
                            break;
                        }
                        Ok(p) => {
                            assert_ne!(
                                p.status,
                                StreamStatus::Finished,
                                "truncated prefix must not finish"
                            );
                            pos += p.consumed;
                        }
                    }
                }
            }
            let mut trailing = encoded.clone();
            trailing.extend(b"NEXT");
            let (out, used) = decode(
                &trailing,
                format,
                DecoderLimits::default(),
                trailing.len(),
                1,
            );
            assert_eq!(out, data);
            assert_eq!(used, encoded.len());
            let mut inf = match format {
                DeflateFormat::Raw => Inflater::new(BitsWrapper::Owned(trailing.as_slice())),
                DeflateFormat::Zlib => Inflater::new_zlib(BitsWrapper::Owned(trailing.as_slice())),
                DeflateFormat::Gzip => Inflater::new_gzip(BitsWrapper::Owned(trailing.as_slice())),
            };
            while inf.read_deflate_block().unwrap().is_some() {}
            assert!(inf.is_finished(), "legacy completion status");
            assert_eq!(inf.into_inner().read_u8().unwrap(), b'N');
            if format != DeflateFormat::Raw {
                let mut corrupt = encoded;
                *corrupt.last_mut().unwrap() ^= 1;
                let mut d = StreamDecoder::new(format, DecoderLimits::default()).unwrap();
                let e = d.process(&corrupt, &mut [0; 128], true).unwrap_err();
                assert_eq!(e.kind, StreamErrorKind::InvalidData);
                assert_eq!(e.produced, data.len());
                assert!(!d.is_finished(), "bad trailer must not verify");
            }
        }
    }
    struct Pausing<'a> {
        data: &'a [u8],
        pause: bool,
        kind: BitsErrorKind,
    }
    impl Bits for Pausing<'_> {
        fn next_u8(&mut self) -> Result<Option<u8>, BitsError> {
            self.pause = !self.pause;
            if self.pause {
                return Err(self.kind.into());
            }
            self.data.next_u8()
        }
    }
    #[test]
    fn legacy_would_block_preserves_partial_state() {
        let encoded = encode(&vec![12; 40000], DeflateFormat::Gzip);
        for kind in [BitsErrorKind::WouldBlock, BitsErrorKind::Interrupted] {
            let mut inf = Inflater::new_gzip(BitsWrapper::Owned(Pausing {
                data: &encoded,
                pause: false,
                kind,
            }));
            let mut decoded = Vec::<u8>::new();
            let mut pauses = 0;
            loop {
                match inf.read_deflate_block() {
                    Ok(Some(out)) => decoded.extend_from_slice(out),
                    Ok(None) => break,
                    Err(e) => {
                        assert_eq!(e.kind(), kind);
                        pauses += 1;
                    }
                }
            }
            assert!(
                pauses > 10,
                "must pause inside headers, symbols, and trailers"
            );
            assert_eq!(decoded, vec![12; 40000]);
        }
    }
    #[test]
    fn legacy_io_failure_is_sticky() {
        use core::cell::Cell;
        struct Failing<'a>(&'a Cell<usize>);
        impl Bits for Failing<'_> {
            fn next_u8(&mut self) -> Result<Option<u8>, BitsError> {
                self.0.set(self.0.get() + 1);
                Err(BitsErrorKind::PermissionDenied.into())
            }
        }
        let calls = Cell::new(0);
        let mut inf = Inflater::new(BitsWrapper::Owned(Failing(&calls)));
        let first = inf.read_deflate_block().unwrap_err();
        assert_eq!(first.kind(), BitsErrorKind::PermissionDenied);
        assert_eq!(inf.read_deflate_block().unwrap_err(), first);
        assert_eq!(calls.get(), 1, "terminal errors must not retry the source");
    }
    #[test]
    fn reference_codec_differential_fragmentation() {
        let mut rng = Random::new_seed(1951);
        for size in [0, 1, 31, 1024, 32767, 32768, 32769, 70000] {
            for alphabet in [16, 256] {
                let data: Vec<_> = (0..size)
                    .map(|_| (u16::from(rng.next_u8()) % alphabet) as u8)
                    .collect();
                for level in [0, 1, 6, 10] {
                    let raw = miniz_oxide::deflate::compress_to_vec(&data, level);
                    let zlib = miniz_oxide::deflate::compress_to_vec_zlib(&data, level);
                    assert_eq!(
                        decode(&raw, DeflateFormat::Raw, DecoderLimits::default(), 7, 31).0,
                        data
                    );
                    assert_eq!(
                        decode(&zlib, DeflateFormat::Zlib, DecoderLimits::default(), 7, 31).0,
                        data
                    );
                }
                let raw = encode(&data, DeflateFormat::Raw);
                let zlib = encode(&data, DeflateFormat::Zlib);
                assert_eq!(miniz_oxide::inflate::decompress_to_vec(&raw).unwrap(), data);
                assert_eq!(
                    miniz_oxide::inflate::decompress_to_vec_zlib(&zlib).unwrap(),
                    data
                );
            }
        }
    }
    #[test]
    fn malformed_mutations_stay_bounded() {
        let seed = include_bytes!("fixtures/dynamic.deflate");
        let mut rng = Random::new_seed(33);
        for n in 0..1000 {
            let mut data: Vec<_> = if n % 2 == 0 {
                seed.to_vec()
            } else {
                (0..(n % 128)).map(|_| rng.next_u8()).collect()
            };
            if !data.is_empty() {
                let index = usize::from(rng.next_u16()) % data.len();
                if let Some(byte) = data.get_mut(index) {
                    *byte ^= rng.next_u8();
                }
            }
            let limits = DecoderLimits {
                max_output_bytes: 4096,
                max_input_bytes: 65536,
                max_header_bytes: 128,
                max_blocks: 64,
                ..DecoderLimits::default()
            };
            let mut d = StreamDecoder::new(DeflateFormat::Raw, limits).unwrap();
            let mut pos = 0;
            let mut stopped = false;
            for _ in 0..10000 {
                match d.process(data.get(pos..).unwrap_or_default(), &mut [0; 17], true) {
                    Ok(p) => {
                        pos += p.consumed;
                        if p.status == StreamStatus::Finished {
                            stopped = true;
                            break;
                        }
                    }
                    Err(_) => {
                        stopped = true;
                        break;
                    }
                }
                assert!(d.total_out() <= 4096, "bounded expansion");
            }
            assert!(
                stopped,
                "finite malicious input must terminate under limits"
            );
        }
    }
}
