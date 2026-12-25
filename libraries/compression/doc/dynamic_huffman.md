# Dynamic Huffman encoding

The encoder now compares stored, fixed, and dynamic representations for every
compressed block. `CompressLevel::None` continues to force stored blocks. Other
levels retain their existing LZ77 match-search effort and 32 KiB block boundaries.
There is no public API change or additional runtime dependency.

The comparison counts the actual generated dynamic header, code-length repeats,
EOB, and length/distance extra bits. Stored costs include padding from the current
bit offset and LEN/NLEN; final compressed-block costs include terminal byte
padding. Ties prefer fixed over dynamic. This is a per-block choice for the
existing tokens and generated trees, not a global search over block boundaries,
LZ77 parses, or alternative header run-length encodings.

Canonical Huffman trees normally use a min-heap. If a tree exceeds its bit limit,
binary package-merge finds optimal weighted lengths within that limit. Data codes
are limited to 15 bits, header codes to 7. Package-merge storage/work is bounded
by alphabet size times the bit limit, independent of stream length. The header
uses greedy codes 16/17/18 over concatenated literal/distance code lengths. Unused
distance alphabets get a dummy one-bit code, and singleton code-length alphabets
get a second symbol to keep that header tree complete. Empty blocks bypass match
search and histograms: the fixed empty block already beats the other headers.

## Compression size

These measurements use the deterministic native benchmark corpus at Default,
with raw framing. Ratios are reductions relative to **compressed baseline bytes**,
not reductions relative to input bytes.

| Input | Input bytes | Fixed/stored baseline | Automatic blocks | Smaller output |
| --- | ---: | ---: | ---: | ---: |
| Empty | 0 | 2 | 2 | 0% |
| Tiny XML | 65 | 48 | 48 | 0% |
| Block-boundary plaintext | 32,768 | 317 | 158 | 50.2% |
| Block-boundary plaintext | 32,769 | 318 | 159 | 50.0% |
| Generated XML | 84,686 | 12,841 | 9,362 | 27.1% |
| Synthetic PNG scanlines | 65,600 | 1,543 | 1,328 | 13.9% |
| Zeros | 65,536 | 421 | 92 | 78.1% |
| Pseudorandom | 65,536 | 65,548 | 65,548 | 0% |

Complete measurements for all five levels and three wrappers are preserved in
[baseline sizes](deflate_fixed_sizes.csv) and [automatic sizes](deflate_dynamic_sizes.csv).
The 128 MiB pseudorandom input encoded to 134,238,216 zlib bytes in both versions.

## Native timing comparison

The following are observed mean throughput figures, in uncompressed MiB/s.
These are native end-to-end encoder measurements, not wasm results.

| Input, Default level | Fixed/stored baseline | Automatic blocks | Encoding time change |
| --- | ---: | ---: | ---: |
| Generated XML | 76.94 | 71.81 | +7.1% |
| Synthetic PNG scanlines | 139.16 | 128.09 | +8.6% |
| Zeros | 214.65 | 206.63 | +3.9% |
| 64 KiB pseudorandom | 32.88 | 31.59 | +4.1% |
| 128 MiB pseudorandom, zlib | 30.36 | 24.96 | +21.6% |

Tiny XML latency rose from 1.237 to 3.991 microseconds without changing its 48-byte
output: constructing and rejecting the dynamic candidate costs more than it
saves there. Empty-stream latency fell from 0.159 to 0.043 microseconds because
of the explicit empty-block shortcut, not dynamic compression.

[Timing data](deflate_dynamic_timings.csv) includes mean confidence intervals
and stored-only None controls. The controls varied too: approximately +2% for
XML, +7% for PNG, +4% for small random data, and +10% for large random data.
Consequently, small observed differences should not be attributed entirely to
tree construction. Pinning reduces migration between heterogeneous cores, but
does not eliminate frequency scaling, other host activity, or code-layout effects.
Incompressible inputs gain no size reduction yet still incur candidate-building
work. Keep that cost visible rather than extrapolating the XML benefit to all data.

## Reproduction and scope

Measurements used Rust 1.99.1 (`58cf8f9c3`, LLVM 23.1.1), Linux x86_64,
an Intel Core i7-1280P, Cargo's optimized bench profile, no custom `RUSTFLAGS`,
and CPU affinity fixed to logical CPU 4. The fixed baseline is the encoder
captured immediately before this change, with source SHA-256
`098370f1f182dcad6325ba1485dc5b85f4a570cba176134b41b13719a10fda70`.
Tokenization, corpus, and wrappers were identical. Baseline and automatic
executables were built separately and run sequentially with the same Criterion
settings. No compilation ran concurrently with the timed comparisons.

Run the baseline command on the pre-change encoder, then the comparison command
on the automatic encoder. Linux affinity is optional on other hosts:

```sh
IROX_DEFLATE_SIZES=/tmp/fixed.csv taskset -c 4 cargo bench -p irox-compression --bench deflate -- 'deflate/encode/(empty|tiny_xml|xml|png_scanlines|zeros|random)/(Default|None)' --sample-size 30 --warm-up-time 0.2 --measurement-time 1 --save-baseline fixed-pinned
IROX_DEFLATE_SIZES=/tmp/automatic.csv taskset -c 4 cargo bench -p irox-compression --bench deflate -- 'deflate/encode/(empty|tiny_xml|xml|png_scanlines|zeros|random)/(Default|None)' --sample-size 30 --warm-up-time 0.2 --measurement-time 1 --baseline fixed-pinned
```

Large comparisons used `IROX_DEFLATE_LARGE_MIB=128`, filter
`deflate/large/encode_zlib`, ten samples, and 0.1-second warm-up. Criterion
extended the nominal one-second measurement window to complete ten full-stream
iterations. Both large input and encoded input exceed the host's 24 MiB L3.
Whole-output equality through both decoding APIs is checked before timing.
See [the benchmark guide](benchmarks.md) for the memory requirements and CSV format.

Coverage includes exhaustive small bounded-tree optima, skewed frequencies
forcing both 15-bit and 7-bit limiting, canonical prefix freedom, sparse/singleton
alphabets, repeat boundaries, measured versus emitted bit counts at all eight
bit offsets, block choice including final padding, sync-flush transitions, and
all levels/wrappers. The independent Python suite decodes emitted streams with
zlib and exercises ZIP/gzip TAR integration. A de Bruijn input forces a dynamic
literal-only block with no matches, independently checking the unused-distance
case. No new third-party dependency is required for these runtime paths.
