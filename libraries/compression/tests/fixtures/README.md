# Reference DEFLATE fixtures

Generated with Python's standard-library `zlib` (zlib 1.3.1.zlib-ng). `plain.bin` is
`b'The quick brown fox jumps over the lazy dog.\n' * 1400 + bytes(range(256)) * 100`.
These reference streams are independent of the Rust encoder.

- `dynamic.deflate`: `compressobj(6, DEFLATED, -15, 8, Z_DEFAULT_STRATEGY)`.
- `fixed.deflate`: `compressobj(6, DEFLATED, -15, 8, Z_FIXED)`.
- `stored.deflate`: `compressobj(0, DEFLATED, -15, 8, Z_DEFAULT_STRATEGY)`.
- `mixed.deflate`: `compressobj(wbits=-15)`, compress the first 15000 bytes,
  `flush(Z_SYNC_FLUSH)`, compress the rest, then `flush()`.
- `plain.zlib`: `zlib.compress(plain)`.
- `plain.gz`: `gzip.compress(plain, mtime=0)`.

Each compressor is fed the entire plain input and flushed with `Z_FINISH` unless
noted otherwise. Tests compare all decoded bytes with `plain.bin`.

Hand-assembled RFC 1951 edge cases, also decoded independently with Python zlib:

- `repeat-boundary.deflate`: empty dynamic block; code-length repeat 16 spans
  the literal/distance alphabet boundary. Literal symbols 254..257 and distance
  symbols 0..3 have length 2; EOB is the only data symbol.
- `distance-window.deflate`: stored bytes `bytes(range(256)) * 128`, followed
  by a fixed block with length 258/distance 32768, length 258/distance 1, and EOB.
- `optional.gz`: `plain.gz` with extra bytes `abc`, name `name`, comment `comment`,
  and the low 16 bits of the header CRC-32. All optional header flags are set.
