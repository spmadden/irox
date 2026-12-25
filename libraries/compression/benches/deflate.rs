// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Native end-to-end codec benchmarks; see ../doc/benchmarks.md.
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use irox_bits::{Bits, BitsWrapper, MutBits};
use irox_compression::deflate::{CompressLevel, DeflateFormat, DeflaterBuilder, Inflater};
use irox_tools::random::{Random, PRNG};
use std::fmt::Write as _;
use std::hint::black_box;
use std::io::{self, Write};

const LEVELS: &[CompressLevel] = &[
    CompressLevel::None,
    CompressLevel::BestSpeed,
    CompressLevel::Default,
    CompressLevel::BestCompression,
    CompressLevel::UberCompression,
];
const FORMATS: &[DeflateFormat] = &[DeflateFormat::Raw, DeflateFormat::Zlib, DeflateFormat::Gzip];
const PLAIN: &[u8] = include_bytes!("../tests/fixtures/plain.bin");

struct Corpus {
    name: &'static str,
    data: Vec<u8>,
}

#[expect(
    clippy::expect_used,
    reason = "formatting benchmark setup must succeed"
)]
fn corpus() -> Vec<Corpus> {
    let mut xml = String::from("<?xml version=\"1.0\"?><document>");
    for i in 0..1000 {
        // Unique values intermixed with repeated tags model document XML.
        write!(
            xml,
            "<row id=\"{i}\"><name>Item {i}</name><amount>{}</amount><status>active</status></row>",
            (i * 137) % 10000
        )
        .expect("format XML corpus");
    }
    xml.push_str("</document>");

    // Synthetic PNG scanlines: 256x64 RGBA gradient with the Sub filter.
    // This is filtered pixel data, not an already-compressed PNG container.
    let mut scanlines = Vec::new();
    for y in 0..64u8 {
        let pixels: Vec<u8> = (0..=255u8).flat_map(|x| [x, y, x ^ y, 255]).collect();
        scanlines.push(1);
        scanlines.extend(
            pixels
                .iter()
                .zip(core::iter::repeat_n(0, 4).chain(pixels.iter().copied()))
                .map(|(value, previous)| value.wrapping_sub(previous)),
        );
    }
    let mut random = Random::new_seed(1951);
    let noise: Vec<u8> = (0..65536).map(|_| random.next_u8()).collect();
    vec![
        Corpus {
            name: "empty",
            data: Vec::new(),
        },
        Corpus {
            name: "tiny_xml",
            data: b"<document><title>Hello</title><body>Hello world</body></document>".to_vec(),
        },
        Corpus {
            name: "block_32768",
            data: PLAIN.iter().copied().take(32768).collect(),
        },
        Corpus {
            name: "block_32769",
            data: PLAIN.iter().copied().take(32769).collect(),
        },
        Corpus {
            name: "xml",
            data: xml.into_bytes(),
        },
        Corpus {
            name: "png_scanlines",
            data: scanlines,
        },
        Corpus {
            name: "zeros",
            data: vec![0; 65536],
        },
        Corpus {
            name: "random",
            data: noise,
        },
    ]
}

// A codec failure must abort a benchmark instead of measuring its error path.
#[expect(
    clippy::expect_used,
    reason = "codec failures invalidate benchmark results"
)]
fn encode(
    data: &[u8],
    level: CompressLevel,
    format: DeflateFormat,
    chunk: Option<usize>,
) -> Vec<u8> {
    let mut encoder = DeflaterBuilder::default()
        .set_compression_level(level)
        .set_format(format)
        .build();
    let mut output = Vec::new();
    if let Some(size) = chunk {
        for input in data.chunks(size) {
            encoder.write_all_bytes(input).expect("encode input");
            encoder.flush().expect("sync flush");
            while let Some(byte) = encoder.next_u8().expect("drain output") {
                output.push(byte);
            }
        }
        encoder.finish().expect("finish encoding");
        while let Some(byte) = encoder.next_u8().expect("drain final output") {
            output.push(byte);
        }
        output
    } else {
        encoder.write_all_bytes(data).expect("encode input");
        encoder.into_bytes().expect("finish encoding")
    }
}

#[expect(
    clippy::expect_used,
    reason = "codec failures invalidate benchmark results"
)]
fn decode(data: &[u8], format: DeflateFormat, bytes_api: bool) -> Vec<u8> {
    let wrap = BitsWrapper::Owned(data);
    let mut inflater = match format {
        DeflateFormat::Raw => Inflater::new(wrap),
        DeflateFormat::Zlib => Inflater::new_zlib(wrap),
        DeflateFormat::Gzip => Inflater::new_gzip(wrap),
    };
    let mut output = Vec::new();
    if bytes_api {
        let mut input = inflater.to_bits();
        while let Some(byte) = input.next_u8().expect("inflate byte stream") {
            output.push(byte);
        }
    } else {
        while let Some(block) = inflater.read_deflate_block().expect("inflate block") {
            output.extend_from_slice(block);
        }
    }
    output
}

#[expect(
    clippy::expect_used,
    reason = "size report failures invalidate benchmark output"
)]
fn encoding(c: &mut Criterion) {
    let corpus = corpus();
    let mut group = c.benchmark_group("deflate/encode");
    for case in &corpus {
        // Report operations/s for empty input, bytes/s for every other case.
        group.throughput(if case.data.is_empty() {
            Throughput::Elements(1)
        } else {
            Throughput::Bytes(case.data.len() as u64)
        });
        for level in LEVELS {
            let encoded = encode(&case.data, *level, DeflateFormat::Raw, None);
            assert_eq!(
                decode(&encoded, DeflateFormat::Raw, false),
                case.data,
                "invalid benchmark output"
            );
            group.bench_with_input(
                BenchmarkId::new(format!("{}/{level:?}", case.name), case.data.len()),
                &case.data,
                |b, data| b.iter(|| encode(black_box(data), *level, DeflateFormat::Raw, None)),
            );
        }
    }
    group.finish();

    // CSV output is independent of Criterion timing output and includes every
    // wrapper and level even when Criterion's benchmark filter excludes a case.
    let mut sizes = String::from("case,input_bytes,level,format,output_bytes,output_over_input\n");
    for case in &corpus {
        for level in LEVELS {
            for format in FORMATS {
                let encoded = encode(&case.data, *level, *format, None);
                assert_eq!(
                    decode(&encoded, *format, false),
                    case.data,
                    "invalid benchmark output"
                );
                let ratio = if case.data.is_empty() {
                    String::from("n/a")
                } else {
                    format!("{:.6}", encoded.len() as f64 / case.data.len() as f64)
                };
                writeln!(
                    sizes,
                    "{},{},{level:?},{format:?},{},{ratio}",
                    case.name,
                    case.data.len(),
                    encoded.len()
                )
                .expect("format size report");
            }
        }
    }
    let path = std::env::var_os("IROX_DEFLATE_SIZES");
    let result = if let Some(path) = path {
        std::fs::write(path, sizes)
    } else {
        io::stdout().lock().write_all(sizes.as_bytes())
    };
    // Benchmark entry points cannot return Result; do not silently lose a report.
    result.expect("write compression size report");
}

fn wrappers_and_streaming(c: &mut Criterion) {
    let data = corpus()
        .into_iter()
        .find(|case| case.name == "xml")
        .map(|case| case.data)
        .unwrap_or_default();
    assert!(!data.is_empty(), "XML benchmark corpus missing");
    let mut group = c.benchmark_group("deflate/wrappers");
    group.throughput(Throughput::Bytes(data.len() as u64));
    for format in FORMATS {
        group.bench_function(format!("{format:?}"), |b| {
            b.iter(|| encode(black_box(&data), CompressLevel::Default, *format, None))
        });
    }
    group.finish();
    let mut group = c.benchmark_group("deflate/sync_flush");
    group.throughput(Throughput::Bytes(data.len() as u64));
    for chunk in [1024, 16384] {
        let encoded = encode(
            &data,
            CompressLevel::Default,
            DeflateFormat::Zlib,
            Some(chunk),
        );
        assert_eq!(
            decode(&encoded, DeflateFormat::Zlib, false),
            data,
            "invalid sync-flush output"
        );
        group.bench_function(format!("zlib_{chunk}"), |b| {
            b.iter(|| {
                encode(
                    black_box(&data),
                    CompressLevel::Default,
                    DeflateFormat::Zlib,
                    Some(chunk),
                )
            })
        });
    }
    group.finish();
}

fn decoding(c: &mut Criterion) {
    // All reference fixtures decode to the same bytes, so block formats and
    // wrappers are compared with the same uncompressed-byte throughput basis.
    let fixtures: &[(&str, &[u8], DeflateFormat)] = &[
        (
            "stored",
            include_bytes!("../tests/fixtures/stored.deflate"),
            DeflateFormat::Raw,
        ),
        (
            "fixed",
            include_bytes!("../tests/fixtures/fixed.deflate"),
            DeflateFormat::Raw,
        ),
        (
            "dynamic",
            include_bytes!("../tests/fixtures/dynamic.deflate"),
            DeflateFormat::Raw,
        ),
        (
            "zlib",
            include_bytes!("../tests/fixtures/plain.zlib"),
            DeflateFormat::Zlib,
        ),
        (
            "gzip",
            include_bytes!("../tests/fixtures/plain.gz"),
            DeflateFormat::Gzip,
        ),
    ];
    let mut group = c.benchmark_group("deflate/decode");
    group.throughput(Throughput::Bytes(PLAIN.len() as u64));
    for (name, data, format) in fixtures {
        for bytes_api in [false, true] {
            assert_eq!(
                decode(data, *format, bytes_api),
                PLAIN,
                "invalid reference fixture"
            );
            let api = if bytes_api { "bytes" } else { "blocks" };
            group.bench_function(format!("{name}/{api}"), |b| {
                b.iter(|| decode(black_box(data), *format, bytes_api))
            });
        }
    }
    group.finish();
}

// Explicit opt-in keeps routine smoke runs small and avoids silently allocating
// hundreds of MiB on developer machines. Size is part of each benchmark ID.
#[expect(
    clippy::expect_used,
    reason = "invalid workload configuration must abort"
)]
fn large(c: &mut Criterion) {
    let Some(mib) = std::env::var_os("IROX_DEFLATE_LARGE_MIB") else {
        return;
    };
    let mib: usize = mib
        .to_str()
        .expect("large size must be UTF-8")
        .parse()
        .expect("large size must be a positive integer MiB");
    assert!(mib > 0, "large input must not be empty");
    let size = mib.checked_mul(1024 * 1024).expect("large size overflow");
    let mut data = vec![0; size];
    let mut random = Random::new_seed(1951);
    for bytes in data.chunks_mut(8) {
        for (dest, source) in bytes.iter_mut().zip(random.next_u64().to_le_bytes()) {
            *dest = source;
        }
    }
    // Unlike repeated zeros, the compressed input of the decoder is also large.
    let encoded = encode(&data, CompressLevel::Default, DeflateFormat::Zlib, None);
    // Detect an accidentally repetitive generator: both sides must have a
    // genuinely large footprint for this workload to exercise memory traffic.
    assert!(
        encoded.len() >= size - size / 10,
        "large input unexpectedly compressible"
    );
    writeln!(
        io::stderr().lock(),
        "large workload: input_bytes={size}, encoded_bytes={}",
        encoded.len()
    )
    .expect("report large workload sizes");
    assert_eq!(
        decode(&encoded, DeflateFormat::Zlib, false),
        data,
        "large round trip failed"
    );
    assert_eq!(
        decode(&encoded, DeflateFormat::Zlib, true),
        data,
        "large byte-adapter round trip failed"
    );
    let mut group = c.benchmark_group("deflate/large");
    group.sample_size(10);
    group.throughput(Throughput::Bytes(size as u64));
    for level in [CompressLevel::None, CompressLevel::Default] {
        group.bench_function(
            BenchmarkId::new(format!("encode_zlib/{level:?}"), size),
            |b| b.iter(|| encode(black_box(&data), level, DeflateFormat::Zlib, None)),
        );
    }
    for bytes_api in [false, true] {
        let api = if bytes_api { "bytes" } else { "blocks" };
        group.bench_function(BenchmarkId::new(format!("decode_zlib/{api}"), size), |b| {
            b.iter(|| decode(black_box(&encoded), DeflateFormat::Zlib, bytes_api))
        });
    }
    group.finish();
}

criterion_group!(benches, encoding, wrappers_and_streaming, decoding, large);
criterion_main!(benches);
