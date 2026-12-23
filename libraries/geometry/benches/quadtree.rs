// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#[path = "../tests/support/mod.rs"]
pub mod support;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use irox_geometry::{CellBounds, QuadtreeError, Vector, Vector2D};
use std::hint::black_box;
use support::clouds::{spiral, Distribution, Generator, SEED};
use support::{networks, summarize, visible, walk, Tree};

// A failed operation must never count as a fast iteration.
fn check<T>(result: Result<T, QuadtreeError>) {
    assert!(
        result.is_ok(),
        "quadtree operation failed: {:?}",
        result.err()
    );
}

fn benchmark(
    c: &mut Criterion,
    name: &str,
    positions: &[Vector<f64>],
) -> Result<(), Box<dyn std::error::Error>> {
    let n = positions.len();
    let points: Vec<_> = positions.iter().map(Vector2D::to_point).collect();
    let mut group = c.benchmark_group(format!("quadtree/{name}"));
    group.throughput(Throughput::Elements(n as u64));
    let mut tree = Tree::build(&points)?;
    group.bench_function(BenchmarkId::new("build", n), |b| {
        b.iter(|| check(black_box(Tree::build(black_box(&points)))));
    });
    group.bench_function(BenchmarkId::new("rebuild_points", n), |b| {
        b.iter(|| {
            check(tree.rebuild(black_box(&points)));
            black_box(&tree);
        });
    });
    group.bench_function(BenchmarkId::new("rebuild_vectors", n), |b| {
        b.iter(|| {
            check(tree.rebuild_by(black_box(positions), |p| (p.vx, p.vy)));
            black_box(&tree);
        });
    });
    group.bench_function(BenchmarkId::new("summarize", n), |b| {
        b.iter(|| {
            check(summarize(&mut tree, black_box(positions)));
            black_box(&tree);
        });
    });

    // Filtering out the reduction benchmark must still leave a summarized tree.
    summarize(&mut tree, positions)?;
    group.bench_function(BenchmarkId::new("walk_all", n), |b| {
        b.iter(|| {
            for (i, &p) in positions.iter().enumerate() {
                check(black_box(walk(&tree, i, p)));
            }
        });
    });

    // Pan across 32 occupied locations at a fixed zoom. Reuse the output buffer.
    let half = Vector::splat(tree.root().ok_or("empty benchmark fixture")?.bounds.width() / 32.0);
    let views: Vec<_> = positions
        .iter()
        .step_by((n / 32).max(1))
        .take(32)
        .map(|&p| CellBounds {
            min: p - half,
            max: p + half,
        })
        .collect();
    let mut ids = Vec::with_capacity(n);
    group.throughput(Throughput::Elements(views.len() as u64));
    group.bench_function(BenchmarkId::new("viewports", n), |b| {
        b.iter(|| {
            for &view in &views {
                check(visible(&tree, positions, view, &mut ids));
                black_box(&ids);
            }
        });
    });
    group.finish();
    Ok(())
}

fn run_layouts(c: &mut Criterion) -> Result<(), Box<dyn std::error::Error>> {
    for n in [100, 1024, 4096, 16_384] {
        let positions = Generator::new(SEED).generate(Distribution::Uniform, n)?;
        benchmark(c, "uniform", &positions)?;
    }
    for (name, distribution) in [
        ("grid", Distribution::Grid),
        ("duplicates", Distribution::Duplicates),
        ("clusters", Distribution::Clusters),
    ] {
        let positions = Generator::new(SEED).generate(distribution, 4096)?;
        benchmark(c, name, &positions)?;
    }
    benchmark(c, "spiral", &spiral(4096))?;
    benchmark(c, "campus", &networks::campus().positions)?;
    benchmark(c, "regional_grid", &networks::regional_grid().positions)?;
    Ok(())
}

fn layouts(c: &mut Criterion) {
    let result = run_layouts(c);
    assert!(result.is_ok(), "quadtree benchmark failed: {result:?}");
}

criterion_group!(benches, layouts);
criterion_main!(benches);
