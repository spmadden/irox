# Buffer choices for DEFLATE

The encoder stages 32 KiB in a retained `Vec<u8>` and appends encoded bytes to
`VecDeque<u8>`. The compatibility inflater uses a fixed history in the shared
streaming decoder and a `Vec<u8>` for its whole decoded block. Its `Bits` adapter
now drains that same block using a cursor. `StreamDecoder` uses a fixed 32 KiB
history and caller-owned output slices. These are different access patterns; a
single buffer replacement need not improve all three.

## Candidates from `irox_tools::buf`

| Implementation | Relevant properties | Compression suitability |
| --- | --- | --- |
| `FixedU8Buf<N>` | Inline `[u8; N]`, contiguous slices, bulk `append`; `pop_front` shifts remaining bytes | Candidate for bounded input staging or output plus a read cursor, not a byte-at-a-time FIFO |
| `FixedBuf<N, T>` | Inline `[Option<T>; N]`; `pop_front` shifts remaining elements | Same capacity constraint, extra per-byte storage; no clear advantage over the byte specialization |
| `RoundU8Buffer<N>` | Inline `[u8; N]`, bounded FIFO, two used slices | Candidate for explicitly bounded queues/history after validating the access methods used |
| `RoundBuffer<N, T>` | Inline `[Option<T>; N]`, bounded FIFO | Generic storage adds occupancy tags; `Option<u8>` is two bytes on the measured native target |
| `UnlimitedBuffer<T>` | Linked 4,096-element pages of `RoundBuffer`; no relocation of older pages, allocated as needed | Possible win for very large undrained queues, but adds page allocation, pointer chasing, and occupancy tags |
| `ArrayBuf` | Packs incoming bytes into fixed arrays of words | Specialized packing rather than a byte queue/history replacement |
| `Linear2DArray` | Heap-allocated rectangular array | No queue or sliding-window operations |
| `AnyHashMap` | `std`-only type-erased map | Outside this codec's buffer needs |

See [buffer exports](../../tools/src/buf.rs) and the individual implementation
files in [tools/src/buf](../../tools/src/buf/).
`pyramids.rs` contains no implementation and is not exported.

The input `Vec` already retains capacity between encoder blocks. Fixed storage
would mainly avoid initial growth, not an allocation on every input block. It
also makes the inline codec state larger, relevant to wasm stacks. A ring cannot
replace the public encoder's unbounded unread-output queue without changing its
contract, nor the inflater's arbitrarily large block output. A separate bounded
history ring would require separating history from returned block storage.

`UnlimitedBuffer` avoids resizing a growing buffer, but appends one element at a
time and allocates/deallocates pages as they are filled/drained. Its `get(index)`
walks the linked list to the indexed page, so it is not constant-time random
access. Current LZ matching needs constant-time indexed slices; it should not
use this buffer. The byte adapter now reads from retained block storage directly, eliminating
its former `UnlimitedBuffer` copy/queue. The bounded streaming decoder does not
accumulate a whole output block. See [streaming contracts](streaming.md).

## Correctness concerns before adoption

The following behaviors were reproduced against the current implementations.
They are reasons to validate/fix the required APIs before using them in the
codec, not new contracts callers should rely on:

- After inserting 10 and 20, then popping 10, both rings' `Buffer::get(0)`
  disagree with their logical `Index[0]`: the generic ring returns `None`, the
  byte ring returns zero, and indexing returns 20. `get` uses the physical array
  index without adding the head. This is unsuitable for sliding-history access.
- After that same operation, `UnlimitedBuffer::get(0)` returns `None` while
  `front()` returns 20. Partial-page consumption must be accounted for before
  using its indexed access.
- `RoundBuffer::clear()` is an empty inherent method; the trait method
  `Buffer::clear()` resets state. Method selection therefore changes behavior.
- `FixedU8Buf::push_front(9)` on `[1, 2, 3]` produces `[9, 1, 1, 1]`, because
  shifting toward the back walks forward. The generic fixed buffer has the same
  forward-shift structure. Avoid adopting these paths without regression coverage.

No production buffer substitutions or tools-buffer fixes are part of the
benchmark addition. In particular, full fill/drain FIFO timing does not establish
correctness for indexed access, wrapping, or other methods.

## Measurement

```sh
cargo bench -p irox-compression --bench buffers
```

The `deflate/buffer_fifo` group compares `VecDeque`, `UnlimitedBuffer`, both
rings, and a `Vec` with sequential cursor-style consumption. Each iteration
pushes/drains 64 KiB in two 32 KiB batches. Construction, growth, page allocation,
and destruction are included; allocated contiguous capacity is reused for the
second batch. All candidates process the same deterministic bytes and compute
the same order-sensitive fingerprint, checked before timing. Queue overhead and
fingerprinting are both timed. This is an intentionally cache-resident staging
workload, not a whole-codec throughput result. The `Vec` candidate can use a
sequential loop over a known complete batch; its result is only applicable when
that consumption pattern fits the caller.

Use these microbenchmarks to identify candidates, then compare whole-codec
throughput with the [DEFLATE benchmarks](benchmarks.md). The separate opt-in large
workload measures input/output memory footprints beyond the host's cache.
