# Working in irox-compression

- Preserve `core`/`alloc` and `wasm32-unknown-unknown` support. Runtime dependencies
  use local workspace crates; third-party reference codecs and benchmark tooling
  belong in dev-dependencies. Native compilation does not establish wasm runtime
  behavior or performance.
- Read [the streaming contracts](doc/streaming.md) before changing decoder APIs.
  `Inflater` and its byte adapter share `StreamDecoder` in
  `src/deflate/stream.rs`; keep validation in that shared engine. Update the
  contracts and tests together when changing progress, EOF, errors, or limits.
- Enforce resource budgets before consuming limited input, expanding output, or
  allocating storage. Include transient old/new buffers during reallocation in
  memory accounting. Whole-block and caller-buffer APIs have different storage
  requirements; keep their limits and allocator exclusions explicit.
- Exercise fragmentation, empty buffers, backpressure, exact/exceeded limits,
  truncated input, partial progress on failure, and trailing-data preservation.
  `tests/streaming.rs` includes independent dev-only reference-codec comparisons;
  self round trips alone cannot establish conformance. The optional Python
  interoperability script and its build prerequisites are documented in
  [the README](README.md).
- Before substituting a `tools::buf` implementation, verify the indexing,
  wrapping, clearing, and empty/full behavior required by the caller, then measure
  that access pattern. See [the buffer review](doc/buffers.md); performance claims
  in a buffer's documentation are not evidence of a whole-codec improvement.
- Compare encoded size separately from throughput. Preserve a pre-change timing
  baseline and size report, use identical corpora/settings, and include controls
  when host variability affects timings. Large-input benchmarks are opt-in;
  choose inputs larger than the host's cache. See [benchmark methodology](doc/benchmarks.md).

Focused checks from the repository root, alongside the root guide's validation:

```sh
cargo test -p irox-compression --offline --all-features
cargo test -p irox-compression --offline --no-default-features
cargo check -p irox-compression --lib --offline --no-default-features --target wasm32-unknown-unknown
```
