# Bounded, resumable DEFLATE

`StreamDecoder` and `StreamEncoder` accept borrowed input/output slices, retain
no references to them, and work with `core`/`alloc` on wasm32. They decode/encode
raw DEFLATE, zlib, or one gzip member. No third-party runtime dependency is added.

Both use:

```rust,ignore
let progress = codec.process(input, output, end_of_input)?;
```

Advance input by `progress.consumed`, use only `output[..progress.produced]`,
then act on `progress.status`:

| Status | Caller action |
| --- | --- |
| `NeedsInput` | Supply another input fragment. Buffered partial fields are retained. |
| `NeedsOutput` | Supply output space and resubmit unconsumed input. |
| `BlockEnd` | Non-final decoder block boundary; continue processing. This is not end of stream. |
| `Finished` | The stream/member is complete; zlib/gzip trailers have been verified. |

An empty input slice with `end_of_input=false` is temporary, not EOF. Set the
flag only when EOF follows the supplied slice, including an empty final slice.
If backpressure stops processing before consuming it, resubmit the remaining
suffix with that flag still true. A decoder converts a request for more input
at declared EOF into `UnexpectedEof`. The encoder accepts finish only after
consuming the entire supplied slice; further nonempty input is then an error.
Completion is idempotent when called again with no additional encoder input.

Empty output slices are legal. Parsing can advance until it needs to produce
output, at which point `NeedsOutput` is returned without writing anything. A
caller repeatedly supplying no required input/output cannot make progress.
Continue until `Finished`, not merely until the output buffer fills or input
runs out. Leave the suffix after the reported consumed bytes for the next
container field/member: valid decoding never looks ahead into those bytes.
Gzip member concatenation is still an explicit caller operation using a new
instance for each member; raw DEFLATE has no integrity checksum.

## Decoder policy and memory

Create `StreamDecoder::new(format, limits)`. Construction is fallible and checks
the memory budget before reserving the history. Default limits are finite:

| Limit | Default |
| --- | ---: |
| Input, including wrapper/trailer | 256 MiB |
| Uncompressed output | 256 MiB |
| Wrapper header, including optional gzip fields/header CRC | 65,536 bytes |
| DEFLATE blocks, including empty blocks | 1,000,000 |
| Working memory budget | 16 MiB |

Set application-specific `DecoderLimits`; defaults are a starting policy, not a
promise that every valid large file fits. Zero output permits an empty stream;
zero header budget permits raw streams only. Exact limits permit completion
without requiring an extra byte of budget. Limits reset for each new decoder;
callers processing many gzip members must enforce an aggregate policy as well.

The chunk decoder allocates its 32 KiB history once using fallible reservation.
Huffman tables, dynamic lengths, trailer bytes, and partial parsing state have
fixed sizes. No allocations are made during `process`. The conservative
`StreamDecoder::WORKING_MEMORY_BYTES` exposes its fixed requested-storage charge;
setting the memory limit below that fails before allocation. Caller buffers,
caller-owned sources, stack, and allocator metadata/rounding are outside this
budget; it is not an operating-system RSS cap.

Output limits are checked before accepting a literal, stored payload, or match
expansion, not after returning a complete block. Rejecting a command that would
exceed a limit may leave part of the permitted budget unused. Input/header/block
counters are checked before their corresponding consumption. Limits bound work
as well as output: long unterminated gzip names/comments and streams of empty
blocks cannot bypass the header/input/block policies. Applications still control
call scheduling and may impose their own per-task deadlines.

## Failure and verification

`StreamError` reports the kind, per-call consumed/produced prefixes, and cumulative
`u64` counters. An error can follow partial input consumption and output writes.
Its reported output prefix is initialized; bytes outside that prefix are not
modified. Errors are sticky: subsequent processing returns the same kind with
zero new progress. Use a new codec after a terminal error.

Decoded bytes are **provisional until `Finished`**. A later trailer failure does
not undo output already written. Applications requiring verified whole objects
should stage output in a bounded temporary destination and commit it only on
success. Checksums detect corruption; they are not authentication. The counters
remain `u64`; only gzip's on-wire ISIZE comparison uses modulo 2^32. Invalid data,
truncation, unsupported dictionaries, resource limits, allocation failure, invalid
encoder state, and counter overflow have explicit error kinds.

`total_in()`, `total_out()`, and `is_finished()` are available on both codecs.
Decoder totals count bytes consumed/written, including bytes emitted on a failing
call. Encoder output totals count delivered bytes, excluding its queued bytes.
`is_finished()` is false after a terminal error.

## Encoder bounds and sync points

`StreamEncoder::new(format, level)` uses the existing encoder. It drains queued
output before accepting enough input to generate another block: at most one
encoded 32 KiB input block plus framing/sync overhead is queued. Input staging,
LZ77 tokens, and Huffman scratch allocations are bounded by block/alphabet size,
not whole-stream size. Unlike the decoder's history construction, those existing
encoder allocations are not fallible; allocation exhaustion follows normal Rust
allocator behavior. The legacy `Deflater` queue remains caller-drained and can
grow if its caller never drains it; use `StreamEncoder` for enforced backpressure.

`sync_flush()` returns `Ok(true)` when it accepts a flush, `Ok(false)` when
pending output must first be drained, or an error after finish/failure. Drain via
`process(&[], output, false)` before retrying a deferred flush. A successful sync
point does not finish the stream and does not verify a decoder trailer. Repeated
flush requests cannot grow an undrained queue. Only request another flush after
the previous one is accepted and drained; a fresh accepted flush creates another
sync point even if no new input was written.

## Existing Bits adapters

`Inflater::new`, `new_zlib`, and `new_gzip` retain their signatures and now share
the new decoder. `Inflater::with_limits(source, format, limits)` changes policy;
construction failures appear on the first read. These adapters accumulate one
whole DEFLATE block before returning it. Their memory charge includes fixed
adapter overhead plus **twice** the block buffer's requested capacity, allowing
for an allocator holding both old and new buffers during geometric growth.
A single large decoded block can therefore exceed their budget while remaining
perfectly valid for the chunk decoder. Use the chunk API to avoid whole-block
storage. The byte adapter consumes that same block using a cursor, without a
second output queue/copy.

`WouldBlock` and `Interrupted` from a `Bits` source preserve the partial block and
parser state so the caller can retry; other errors poison the adapter. Only
`None` from `next_u8` denotes source EOF. Complete block output is returned only
after that block finishes, and final block output waits for trailer verification.
Earlier blocks remain provisional until the stream completes.

The adapters expose counters, completion status, and `into_inner()` for recovering
the source. Their counters report core consumption/decoding, which can be ahead
of output returned to the application as a complete block. After successful completion the source is exactly after the stream
or member. Before completion the adapter can hold a pending/partial byte; early
recovery is not a way to reconstruct the compressed prefix already consumed.

## Verification

From the repository root:

```sh
cargo test -p irox-compression --test streaming
cargo test -p irox-compression --no-default-features
cargo check -p irox-compression --lib --no-default-features --target wasm32-unknown-unknown
```

Tests exercise byte-sized fragmentation, zero-sized buffers, bounded encoder
backpressure, every wrapper/block variant, optional gzip fields, empty blocks,
full-window and overlapping matches, exact and exceeded limits, truncated
prefixes, bad trailers, sticky failures with partial progress, source recovery,
legacy `WouldBlock`, counter boundaries, gzip ISIZE wrap, and deterministic
malformed mutations under resource caps. Dev-only `miniz_oxide` differential
checks exercise independent stored/fixed/dynamic streams at several levels and
sizes through fragmented input/output, in both raw and zlib directions. Existing
reference fixtures and independent encoder/container interoperability checks
remain in use. Native
tests and wasm compilation do not constitute browser runtime verification.
