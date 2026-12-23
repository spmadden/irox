// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#![cfg(feature = "alloc")]

mod support;

#[cfg(test)]
mod tests {
    use super::support::clouds::{spiral, Distribution, Generator, SEED};
    use super::support::networks::{campus, regional_grid, Network};
    use super::support::{summarize, visible, walk, Tree};
    use irox_geometry::{CellBounds, QuadtreeError, Vector, Visit};
    use std::collections::HashSet;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn spiral_matches_default_fdp_placement() {
        let expected = [
            (core::f64::consts::FRAC_1_SQRT_2, 0.0),
            (-0.691_533_681_348_666_9, -1.010_831_918_550_438_4),
            (-0.572_965_009_753_737_9, 1.473_672_656_188_578_2),
        ];
        let positions = spiral(expected.len());
        assert_eq!(positions.len(), expected.len());
        for (p, (x, y)) in positions.iter().zip(expected) {
            assert!((p.vx - x).abs() < 1e-14);
            assert!((p.vy - y).abs() < 1e-14);
        }
    }

    // Rebuild in place, then check the index against the input slice without a
    // second quadtree implementation or any assumptions about its storage.
    fn check_snapshot(tree: &mut Tree, positions: &[Vector<f64>]) -> TestResult {
        tree.rebuild_by(positions, |p| (p.vx, p.vy))?;
        if tree.len() != positions.len() {
            return Err("rebuild changed the point count".into());
        }
        let mut seen = vec![false; positions.len()];
        let mut leaves = Vec::new();
        tree.try_visit(|cell| {
            if *cell.summary != Vector::ZERO || cell.indices.is_empty() {
                return Err(QuadtreeError::InvalidTopology);
            }
            for &i in cell.indices {
                let p = positions.get(i).ok_or(QuadtreeError::InvalidTopology)?;
                if !cell.bounds.contains_xy(p.vx, p.vy) {
                    return Err(QuadtreeError::InvalidTopology);
                }
                if cell.is_leaf() {
                    let present = seen.get_mut(i).ok_or(QuadtreeError::InvalidTopology)?;
                    if *present {
                        return Err(QuadtreeError::InvalidTopology);
                    }
                    *present = true;
                    leaves.push(i);
                }
            }
            Ok(Visit::Descend)
        })?;
        if let Some(i) = seen.iter().position(|&present| !present) {
            return Err(format!("point {i} missing from the leaves").into());
        }
        if tree.root().ok_or("snapshot has no root")?.indices != leaves {
            return Err("root indices differ from the top-down leaf order".into());
        }

        summarize(tree, positions)?;
        tree.try_visit(|cell| {
            // Compare the grouped sum with a direct scan. Use the absolute
            // magnitudes to allow cancellation in cells spanning the origin.
            let mut sum = Vector::ZERO;
            let mut magnitude = Vector::ZERO;
            for &i in cell.indices {
                let &p = positions.get(i).ok_or(QuadtreeError::InvalidTopology)?;
                sum += p;
                magnitude += Vector::new(p.vx.abs(), p.vy.abs());
            }
            let tolerance = magnitude * (2.0 * cell.indices.len() as f64 * f64::EPSILON);
            let error = sum - *cell.summary;
            if !(error.vx.abs() <= tolerance.vx && error.vy.abs() <= tolerance.vy) {
                return Err(QuadtreeError::InvalidTopology);
            }
            Ok(Visit::Descend)
        })
        .map_err(|e| format!("summary disagrees with direct scan ({e})"))?;
        let mut after = Vec::new();
        tree.visit_after(|cell| {
            if cell.is_leaf() {
                after.extend_from_slice(cell.indices);
            }
        })?;
        if leaves != after {
            return Err("top-down and bottom-up leaf orders differ".into());
        }
        Ok(())
    }

    fn check_view(
        tree: &Tree,
        positions: &[Vector<f64>],
        view: CellBounds<f64>,
        ids: &mut Vec<usize>,
    ) -> TestResult {
        visible(tree, positions, view, ids)?;
        ids.sort_unstable();
        let expected: Vec<_> = positions
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                view.min.vx <= p.vx
                    && p.vx < view.max.vx
                    && view.min.vy <= p.vy
                    && p.vy < view.max.vy
            })
            .map(|(i, _)| i)
            .collect();
        if *ids != expected {
            return Err(format!("visible node IDs disagree with direct scan for {view:?}").into());
        }
        Ok(())
    }

    #[test]
    fn seeded_clouds_preserve_indices_and_summaries_across_rebuilds() -> TestResult {
        use Distribution::*;
        let mut generator = Generator::new(SEED);
        let mut tree = Tree::default();
        let mut ids = Vec::new();
        let distributions = [Uniform, Grid, Duplicates, Line, Axes, Extreme, Clusters];
        for (case, kind) in distributions.into_iter().cycle().take(1024).enumerate() {
            let n = generator.next_len();
            let positions = generator.generate(kind, n)?;
            if positions.len() != n {
                return Err(format!("incorrect cloud size for case {case}, {kind:?}").into());
            }
            check_snapshot(&mut tree, &positions)
                .map_err(|e| format!("snapshot failed for case {case}, {kind:?} ({e})"))?;
            let (&p, others) = positions.split_first().ok_or("empty point cloud")?;
            let (_, sources) = walk(&tree, 0, p)?;
            if sources != others.len() {
                return Err(
                    format!("incorrect source count {sources} for case {case}, {kind:?}").into(),
                );
            }
            let root = tree.root().ok_or("cloud has no root")?;
            let half = Vector::splat(root.bounds.width() / 8.0);
            check_view(
                &tree,
                &positions,
                CellBounds {
                    min: p - half,
                    max: p + half,
                },
                &mut ids,
            )?;
        }
        Ok(())
    }

    #[test]
    fn signed_zeros_boundary_ties_and_large_extents_keep_their_indices() -> TestResult {
        let mut tree = Tree::default();
        for positions in [
            vec![
                Vector::new(-0.0, 0.0),
                Vector::new(0.0, -0.0),
                Vector::splat(-0.0),
            ],
            vec![Vector::new(-0.2, -0.1), Vector::new(1.0, 0.0)],
            vec![
                Vector::splat(-1.0),
                Vector::new(-1.0, 0.0),
                Vector::new(1.0, -1.0),
                Vector::ZERO,
            ],
            vec![
                Vector::ZERO,
                Vector::ONE,
                Vector::new(0.0, 1.0),
                Vector::new(1.0, 0.0),
                Vector::ONE,
            ],
            vec![Vector::new(-1.0, 0.0), Vector::splat(2.0_f64.powi(53))],
            vec![
                Vector::splat(-1e307),
                Vector::splat(1e307),
                Vector::new(-1.0, 1.0),
            ],
        ] {
            check_snapshot(&mut tree, &positions)?;
        }
        Ok(())
    }

    // Reject disconnected components, self-loops and duplicate undirected
    // links. Count the single-link nodes to distinguish the two hierarchies.
    fn check_topology(net: &Network, nodes: usize, links: usize, leaves: usize) -> TestResult {
        if net.positions.len() != nodes || net.roles.len() != nodes || net.edges.len() != links {
            return Err(format!("expected {nodes} positions and roles and {links} links").into());
        }
        let mut adjacent = vec![Vec::new(); nodes];
        let mut unique = HashSet::new();
        for &(a, b) in &net.edges {
            if a == b {
                return Err(format!("self-loop at node {a}").into());
            }
            if !unique.insert((a.min(b), a.max(b))) {
                return Err(format!("duplicate link between {a} and {b}").into());
            }
            adjacent.get_mut(a).ok_or("invalid first endpoint")?.push(b);
            adjacent
                .get_mut(b)
                .ok_or("invalid second endpoint")?
                .push(a);
        }
        let count = adjacent.iter().filter(|v| v.len() == 1).count();
        if count != leaves {
            return Err(format!("expected {leaves} single-link nodes, found {count}").into());
        }
        let mut seen = vec![false; nodes];
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            let present = seen.get_mut(i).ok_or("invalid node in traversal")?;
            if !*present {
                *present = true;
                stack.extend_from_slice(adjacent.get(i).ok_or("missing adjacency list")?);
            }
        }
        if let Some(i) = seen.iter().position(|&present| !present) {
            return Err(format!("node {i} is unreachable from node 0").into());
        }
        Ok(())
    }

    fn check_network(net: &Network) -> TestResult {
        let mut tree = Tree::default();
        let n = net.positions.len();
        let expected_sources = n.checked_sub(1).ok_or("empty network")?;
        // Same identities, first in the default FDP spiral, then in their
        // network layout. No old positions or summaries may survive.
        check_snapshot(&mut tree, &spiral(n))?;
        check_snapshot(&mut tree, &net.positions)?;

        let mut ids = Vec::new();
        let root = tree.root().ok_or("network has no root")?.bounds;
        check_view(&tree, &net.positions, root, &mut ids)?;
        let mut cells = 0;
        let mut overlap = None;
        tree.visit_after(|cell| {
            if cell.is_leaf() && cell.indices.len() != 1 {
                overlap = Some(cell.indices);
            }
            cells += 1;
        })?;
        if let Some(indices) = overlap {
            return Err(format!("expected one network node per leaf, found {indices:?}").into());
        }
        for (i, &p) in net.positions.iter().enumerate() {
            let (visited, sources) = walk(&tree, i, p)?;
            if sources != expected_sources {
                return Err(
                    format!("node {i} has {sources} sources, expected {expected_sources}").into(),
                );
            }
            if visited >= cells {
                return Err(format!("no pruning at node {i}").into());
            }
        }
        for &p in net.positions.iter().step_by((n / 32).max(1)).take(32) {
            for zoom in [4.0, 32.0, 256.0] {
                let half = Vector::splat(root.width() / zoom);
                check_view(
                    &tree,
                    &net.positions,
                    CellBounds {
                        min: p - half,
                        max: p + half,
                    },
                    &mut ids,
                )?;
            }
            // Put an actual vertex exactly on the excluded corner.
            check_view(
                &tree,
                &net.positions,
                CellBounds {
                    min: p - Vector::ONE,
                    max: p,
                },
                &mut ids,
            )?;
        }
        Ok(())
    }

    #[test]
    fn campus_switches_and_endpoints() -> TestResult {
        let net = campus();
        check_topology(&net, 4850, 5065, 4608)?;
        check_network(&net)
    }

    #[test]
    fn regional_substations_feeders_and_loads() -> TestResult {
        let net = regional_grid();
        check_topology(&net, 27_873, 28_059, 20_747)?;
        check_network(&net)
    }
}
