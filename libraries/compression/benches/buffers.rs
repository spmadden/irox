// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Candidate output-queue access patterns, not complete codec measurements.
use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use irox_tools::buf::{Buffer, RoundBuffer, RoundU8Buffer, UnlimitedBuffer};
use irox_tools::random::{Random, PRNG};
use std::collections::VecDeque;
use std::hint::black_box;

const BATCH: usize = 32768;
fn fingerprint(hash: u64, byte: u8) -> u64 {
    hash.wrapping_mul(31).wrapping_add(u64::from(byte))
}

#[expect(
    clippy::expect_used,
    reason = "overflow invalidates the buffer workload"
)]
fn ring<B: Buffer<u8> + Default>(input: &[u8]) -> u64 {
    let mut queue = B::default();
    let mut hash = 0;
    for batch in input.chunks(BATCH) {
        for byte in batch {
            queue.push_back(*byte).expect("ring capacity");
        }
        while let Some(byte) = queue.pop_front() {
            hash = fingerprint(hash, byte);
        }
    }
    hash
}
fn deque(input: &[u8]) -> u64 {
    let mut queue = VecDeque::new();
    let mut hash = 0;
    for batch in input.chunks(BATCH) {
        for byte in batch {
            queue.push_back(*byte);
        }
        while let Some(byte) = queue.pop_front() {
            hash = fingerprint(hash, byte);
        }
    }
    hash
}
fn paged(input: &[u8]) -> u64 {
    let mut queue = UnlimitedBuffer::new();
    let mut hash = 0;
    for batch in input.chunks(BATCH) {
        queue.append_slice(batch);
        while let Some(byte) = queue.pop_front() {
            hash = fingerprint(hash, byte);
        }
    }
    hash
}
fn contiguous(input: &[u8]) -> u64 {
    let mut queue = Vec::new();
    let mut hash = 0;
    for batch in input.chunks(BATCH) {
        for byte in batch {
            queue.push(*byte);
        }
        // Model consuming a complete batch through a read cursor. No shifting.
        for byte in &queue {
            hash = fingerprint(hash, *byte);
        }
        queue.clear();
    }
    hash
}
fn buffers(c: &mut Criterion) {
    let mut random = Random::new_seed(1951);
    let input: Vec<_> = (0..65536).map(|_| random.next_u8()).collect();
    let expected = input.iter().copied().fold(0, fingerprint);
    type Candidate = (&'static str, fn(&[u8]) -> u64);
    let candidates: &[Candidate] = &[
        ("vec_deque", deque),
        ("unlimited", paged),
        ("round_generic", ring::<RoundBuffer<BATCH, u8>>),
        ("round_u8", ring::<RoundU8Buffer<BATCH>>),
        ("vec_cursor", contiguous),
    ];
    let mut group = c.benchmark_group("deflate/buffer_fifo");
    group.throughput(Throughput::Bytes(input.len() as u64));
    for (name, run) in candidates {
        assert_eq!(
            run(&input),
            expected,
            "buffer changed byte order or content"
        );
        group.bench_function(*name, |b| b.iter(|| run(black_box(&input))));
    }
    group.finish();
}
criterion_group!(benches, buffers);
criterion_main!(benches);
