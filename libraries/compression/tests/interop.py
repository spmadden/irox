# SPDX-License-Identifier: MIT
# Copyright 2026 IROX Contributors
"""Independent encoder verification using Python's standard library.

Build first: cargo build -p irox-compression --example deflate --features std
Run from repository root: python3 libraries/compression/tests/interop.py
"""
import io
import pathlib
import random
import struct
import subprocess
import tarfile
import tempfile
import zipfile
import zlib

ENCODER = pathlib.Path('target/debug/examples/deflate').resolve()


def literal_only_input():
    # A base-16, order-3 de Bruijn sequence: no repeated three-byte strings,
    # so this encoder cannot find a match. Its narrow literal alphabet still
    # benefits from dynamic codes and exercises the unused distance tree.
    digits = [0] * 48
    result = []

    def visit(index, period):
        if index > 3:
            if 3 % period == 0:
                result.extend(digits[1:period + 1])
            return
        digits[index] = digits[index - period]
        visit(index + 1, period)
        for value in range(digits[index - period] + 1, 16):
            digits[index] = value
            visit(index + 1, index)

    visit(1, 1)
    data = bytes(result)
    assert len(set(zip(data, data[1:], data[2:]))) == len(data) - 2
    return data


def main():
    rng = random.Random(1951)
    cases = [b'', b'a', b'a' * 100000, bytes(range(256)) * 300,
             rng.randbytes(100000), b'<document>hello world</document>\n' * 4000,
             bytes(rng.randrange(8) for _ in range(32767)),
             bytes(rng.randrange(64) for _ in range(32769)),
             b'\x00' * 40000 + rng.randbytes(40000) + b'<row>hello</row>' * 3000]
    # Exercise tiny inputs, automatic-block boundaries, and skewed alphabets.
    for size in [1, 2, 3, 31, 255, 257, 258, 259, 32768, 65536]:
        cases.append(bytes(rng.choices(range(21), weights=[2 ** (i // 2) for i in range(21)], k=size)))
    literal_only = literal_only_input()
    cases.append(literal_only)
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)

        def encode(data, fmt):
            (root / 'input').write_bytes(data)
            subprocess.run([str(ENCODER), fmt, str(root / 'input'),
                            str(root / 'output')], check=True)
            return (root / 'output').read_bytes()

        for data in cases:
            for fmt, bits in [('raw', -15), ('zlib', 15), ('gzip', 31)]:
                encoded = encode(data, fmt)
                dec = zlib.decompressobj(bits)
                assert dec.decompress(encoded) + dec.flush() == data
                assert dec.eof and not dec.unused_data and not dec.unconsumed_tail

        for data, kind in [(b'hello', 1), (bytes(32000), 2), (rng.randbytes(32768), 0), (literal_only, 2)]:
            assert (encode(data, 'raw')[0] >> 1) & 3 == kind

        # Construct a ZIP method-8 entry using our raw stream; Python reads it.
        data = cases[-1]
        name = b'content.xml'
        compressed = encode(data, 'raw')
        crc = zlib.crc32(data)
        local = struct.pack('<IHHHHHIIIHH', 0x04034b50, 20, 0, 8, 0, 0,
                            crc, len(compressed), len(data), len(name), 0) + name + compressed
        central = struct.pack('<IHHHHHHIIIHHHHHII', 0x02014b50, 20, 20, 0, 8, 0, 0,
                              crc, len(compressed), len(data), len(name), 0, 0, 0, 0, 0, 0) + name
        end = struct.pack('<IHHHHIIH', 0x06054b50, 0, 0, 1, 1, len(central), len(local), 0)
        with zipfile.ZipFile(io.BytesIO(local + central + end)) as archive:
            assert archive.read('content.xml') == data

        # Encode a TAR as gzip, then read it through Python's tarfile API.
        tar = io.BytesIO()
        with tarfile.open(fileobj=tar, mode='w') as archive:
            info = tarfile.TarInfo('content.xml')
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        with tarfile.open(fileobj=io.BytesIO(encode(tar.getvalue(), 'gzip')), mode='r:gz') as archive:
            assert archive.extractfile('content.xml').read() == data

        # A PNG scanline uses zlib framing, independently verify the IDAT payload.
        scanline = b'\x00\xff\x00\x00\xff'
        assert zlib.decompress(encode(scanline, 'zlib')) == scanline
    print(f'Passed {len(cases) * 3} independent stream checks, block selection, ZIP, gzip TAR, and PNG scanline checks.')


if __name__ == '__main__':
    main()
