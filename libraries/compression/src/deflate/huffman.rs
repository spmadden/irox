// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Canonical length-limited codes. Ordinary Huffman trees handle the common
//! case; binary package-merge handles trees that exceed DEFLATE's bit limits.
use alloc::{collections::BinaryHeap, vec, vec::Vec};
use core::cmp::Reverse;

#[derive(Clone, Copy, Default)]
pub(super) struct Code {
    /// Already reversed for DEFLATE's least-significant-bit-first writer.
    pub value: u16,
    pub bits: u8,
}
pub(super) struct Codes {
    pub lengths: Vec<u8>,
    codes: Vec<Code>,
}
impl Codes {
    pub fn new(frequencies: &[u32], limit: u8) -> Self {
        Self::from_lengths(lengths(frequencies, limit))
    }
    pub fn from_lengths(lengths: Vec<u8>) -> Self {
        let mut counts = [0u16; 16];
        for bits in &lengths {
            if *bits > 0 {
                if let Some(count) = counts.get_mut(usize::from(*bits)) {
                    *count += 1;
                }
            }
        }
        let mut next = [0u16; 16];
        let mut code = 0;
        let mut previous = 0;
        for (count, next) in counts.iter().zip(next.iter_mut()).skip(1) {
            code = (code + previous) << 1;
            *next = code;
            previous = *count;
        }
        let codes = lengths
            .iter()
            .map(|bits| {
                if *bits == 0 {
                    return Code::default();
                }
                let Some(code) = next.get_mut(usize::from(*bits)) else {
                    return Code::default();
                };
                let value = code.reverse_bits() >> (16 - bits);
                *code += 1;
                Code { value, bits: *bits }
            })
            .collect();
        Self { lengths, codes }
    }
    pub fn code(&self, symbol: usize) -> Code {
        self.codes.get(symbol).copied().unwrap_or_default()
    }
    pub fn cost(&self, frequencies: &[u32]) -> usize {
        self.lengths
            .iter()
            .zip(frequencies)
            .map(|(bits, count)| usize::from(*bits) * *count as usize)
            .sum()
    }
}

// All indices below are allocated node IDs or enumerated symbol IDs, never
// unvalidated input. Alphabets have at most 286 symbols and limits at most 15.
#[expect(
    clippy::indexing_slicing,
    reason = "node and symbol indices are constructed in bounds"
)]
fn lengths(frequencies: &[u32], limit: u8) -> Vec<u8> {
    let mut heap = BinaryHeap::new();
    let mut parents = Vec::new();
    let mut leaves = Vec::new();
    for (symbol, count) in frequencies.iter().enumerate() {
        if *count == 0 {
            continue;
        }
        let node = parents.len();
        parents.push(usize::MAX);
        leaves.push((node, symbol));
        heap.push(Reverse((u64::from(*count), node)));
    }
    while heap.len() > 1 {
        let Some(Reverse((a, left))) = heap.pop() else {
            break;
        };
        let Some(Reverse((b, right))) = heap.pop() else {
            break;
        };
        let parent = parents.len();
        parents[left] = parent;
        parents[right] = parent;
        parents.push(usize::MAX);
        heap.push(Reverse((a + b, parent)));
    }
    let mut lengths = vec![0; frequencies.len()];
    for (mut node, symbol) in leaves {
        let mut depth = 0;
        while parents[node] != usize::MAX {
            depth += 1;
            node = parents[node];
        }
        if depth > limit {
            return package_merge(frequencies, limit);
        }
        lengths[symbol] = depth.max(1);
    }
    lengths
}

struct Package {
    weight: u64,
    children: Option<(usize, usize)>,
    symbol: usize,
}
// Binary package-merge: pair adjacent items at each denomination, merge them
// with the original leaves, then unpack the cheapest 2*n-2 items at the last
// denomination. Leaf occurrence counts are optimal bounded code lengths.
// O(alphabet * limit) nodes/work after sorting. Stable node-ID ties make output
// deterministic. Recursion depth is bounded by `limit`, not the data length.
#[expect(
    clippy::indexing_slicing,
    reason = "package indices refer to previously allocated nodes"
)]
fn package_merge(frequencies: &[u32], limit: u8) -> Vec<u8> {
    let mut nodes: Vec<_> = frequencies
        .iter()
        .enumerate()
        .filter(|(_, f)| **f > 0)
        .map(|(symbol, f)| Package {
            weight: u64::from(*f),
            children: None,
            symbol,
        })
        .collect();
    let mut leaves: Vec<_> = (0..nodes.len()).collect();
    leaves.sort_by_key(|id| (nodes[*id].weight, *id));
    let mut list = leaves.clone();
    for _ in 1..limit {
        let mut pairs = Vec::new();
        for pair in list.as_chunks::<2>().0 {
            let (left, right) = (pair[0], pair[1]);
            pairs.push(nodes.len());
            nodes.push(Package {
                weight: nodes[left].weight + nodes[right].weight,
                children: Some((left, right)),
                symbol: 0,
            });
        }
        let mut merged = Vec::with_capacity(leaves.len() + pairs.len());
        let (mut a, mut b) = (0, 0);
        while a < leaves.len() || b < pairs.len() {
            if b == pairs.len()
                || a < leaves.len() && nodes[leaves[a]].weight <= nodes[pairs[b]].weight
            {
                merged.push(leaves[a]);
                a += 1;
            } else {
                merged.push(pairs[b]);
                b += 1;
            }
        }
        list = merged;
    }
    fn unpack(node: usize, nodes: &[Package], lengths: &mut [u8]) {
        let Some(package) = nodes.get(node) else {
            return;
        };
        if let Some((left, right)) = package.children {
            unpack(left, nodes, lengths);
            unpack(right, nodes, lengths);
        } else if let Some(bits) = lengths.get_mut(package.symbol) {
            *bits += 1;
        }
    }
    let mut lengths = vec![0; frequencies.len()];
    for node in list.iter().take(2 * leaves.len() - 2) {
        unpack(*node, &nodes, &mut lengths);
    }
    lengths
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid(frequencies: &[u32], limit: u8) {
        let codes = Codes::new(frequencies, limit);
        let mut space = 0u32;
        for (count, bits) in frequencies.iter().zip(&codes.lengths) {
            assert_eq!(
                *count == 0,
                *bits == 0,
                "inactive symbols must have no code"
            );
            assert!(*bits <= limit, "code exceeds the bit limit");
            if *bits > 0 {
                space += 1 << (limit - bits);
            }
        }
        if frequencies.iter().filter(|v| **v > 0).count() > 1 {
            assert_eq!(space, 1 << limit, "code tree must be complete");
        }
        for (i, a) in codes.codes.iter().enumerate().filter(|(_, a)| a.bits > 0) {
            for b in codes.codes.iter().skip(i + 1).filter(|b| b.bits > 0) {
                let mask = (1u16 << a.bits.min(b.bits)) - 1;
                assert_ne!(
                    a.value & mask,
                    b.value & mask,
                    "codes must be prefix-free on the wire"
                );
            }
        }
    }
    #[test]
    fn sparse_singleton_and_length_limits() {
        valid(&[0; 286], 15);
        valid(&[0, 0, 100, 0], 15);
        valid(&[1; 286], 15);
        valid(&[1; 19], 7);
        let mut fib = vec![1u32, 1];
        for _ in 2..24 {
            let sum: u32 = fib.iter().rev().take(2).sum();
            fib.push(sum);
        }
        valid(&fib, 15);
        assert!(
            Codes::new(&fib, 15).lengths.contains(&15),
            "skewed tree must exercise limiting"
        );
        let header: Vec<_> = fib.into_iter().take(12).collect();
        valid(&header, 7);
        assert!(
            Codes::new(&header, 7).lengths.contains(&7),
            "header tree must exercise limiting"
        );
    }
    #[test]
    fn package_merge_matches_exhaustive_small_optima() {
        fn search(freqs: &[u32], limit: u8, capacity: usize, cost: usize, best: &mut usize) {
            let Some((first, rest)) = freqs.split_first() else {
                if capacity == 0 {
                    *best = (*best).min(cost);
                }
                return;
            };
            for bits in 1..=limit {
                let used = 1 << (limit - bits);
                if used <= capacity {
                    search(
                        rest,
                        limit,
                        capacity - used,
                        cost + *first as usize * usize::from(bits),
                        best,
                    );
                }
            }
        }
        for n in 2..=5 {
            for seed in 0..20 {
                let freqs: Vec<u32> = (0..n).map(|i| 1 + (i * 13 + seed * 7) % 31).collect();
                let result = package_merge(&freqs, 3);
                let cost: usize = result
                    .iter()
                    .zip(&freqs)
                    .map(|(l, f)| usize::from(*l) * *f as usize)
                    .sum();
                let mut best = usize::MAX;
                search(&freqs, 3, 8, 0, &mut best);
                assert_eq!(cost, best, "bounded code must have optimal weighted length");
            }
        }
    }
}
