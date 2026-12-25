# IROX Compression

Compression algorithms using `core` and `alloc`, with no runtime dependence on
`std` or third-party compression libraries. The default feature set supports
`wasm32-unknown-unknown`; `std` enables file-based examples and fixture tests.

## DEFLATE

`deflate::Deflater` writes raw DEFLATE (ZIP method 8), zlib (PNG IDAT), or gzip
(a gzip member, e.g. containing a TAR). Container creation belongs to the caller;
this crate does not itself write PNG, TAR, ZIP, or document containers.

```rust
use irox_bits::MutBits;
use irox_compression::deflate::{Deflater, DeflateFormat};

let mut encoder = Deflater::new(DeflateFormat::Zlib);
encoder.write_all_bytes(b"hello hello hello")?;
let compressed = encoder.into_bytes()?;
# Ok::<(), irox_bits::BitsError>(())
```

`DeflaterBuilder` selects format and compression level. The default format is
raw DEFLATE. `CompressLevel::None` writes stored blocks; other levels select
bounded LZ77 search effort. Each block chooses the smallest emitted representation
among stored, fixed Huffman, and dynamic Huffman, including dynamic-tree headers,
stored-block alignment, and final-byte padding. Ties favor fixed coding over
dynamic coding. Dynamic data codes are limited to 15 bits and header codes to
7 bits; canonical trees use ordinary Huffman construction with a package-merge
fallback when length limiting is needed. Header lengths use greedy run-length
encoding. Preset dictionaries and optimal LZ77 parsing are not implemented.
Higher levels do not promise a particular ratio.
Matches are limited to each 32 KiB encoder block, trading ratio for bounded work
and memory. Output is deterministic, including gzip headers (no timestamp/name).

For streaming, write through `MutBits`, then drain available bytes through `Bits`.
Full input blocks are encoded automatically. `flush()` emits a byte-aligned sync
point without ending the stream; `finish()` emits the final block and trailer
and permits draining remaining output. Finish is idempotent; writes afterward
fail. `into_bytes()` finishes and collects only output not previously drained.
`next_u8() == None` means the output queue is currently empty. Dropping does not
finish. Drain output regularly to keep memory bounded; undrained output accumulates.

`StreamEncoder` and `StreamDecoder` provide bounded slice-based processing with
explicit input/output progress, backpressure, and completion states. Decoder
limits cover input, output, headers, block count, and working memory; the decoder
uses fixed tables and a 32 KiB history without allocating during processing.
Defaults are finite and configurable. See [streaming contracts and security
considerations](doc/streaming.md).

`Inflater::new`, `new_zlib`, and `new_gzip` retain their APIs and now share this
limited decoder. `Inflater::with_limits` selects another policy. They still return
whole blocks, subject to an additional memory-budget charge. `to_bits()` uses a
cursor over those blocks. Temporary `WouldBlock`/`Interrupted` errors are resumable;
other errors are sticky. Counters, completion status, and source recovery are
available. Gzip decodes one member; preset dictionaries remain unsupported.

Formats follow [RFC 1951](https://www.rfc-editor.org/rfc/rfc1951),
[RFC 1950](https://www.rfc-editor.org/rfc/rfc1950), and
[RFC 1952](https://www.rfc-editor.org/rfc/rfc1952).

## Verification and example

From the repository root:

```sh
cargo test -p irox-compression --all-features
cargo test -p irox-compression --no-default-features
cargo check -p irox-compression --no-default-features --target wasm32-unknown-unknown
cargo run -p irox-compression --example deflate --features std -- zlib input output
cargo build -p irox-compression --example deflate --features std
python3 libraries/compression/tests/interop.py
```

The optional Python 3.9+ interoperability script uses only its standard library,
independently decodes Rust output, and checks ZIP method 8 and gzip TAR integration.
Rust fixture tests cover reference streams, all encoder levels/formats, empty and
multi-block streams, sync flush, finish behavior, and malformed/truncated input.
See `tests/fixtures/README.md` for reference fixture provenance.

## Benchmarks

Native Criterion benchmarks cover compression levels, wrappers, block boundaries,
sync-flush streaming, and stored/fixed/dynamic decoding. They also report encoded
sizes for deterministic inputs. See [benchmark commands and methodology](doc/benchmarks.md).

```sh
cargo bench -p irox-compression --bench deflate
```

[Buffer microbenchmarks and review](doc/buffers.md) evaluate workspace queue
implementations. An opt-in [large-input workload](doc/benchmarks.md#large-input-beyond-cpu-cache)
uses a configurable allocation larger than the host's CPU cache.
