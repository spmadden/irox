// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

use irox_geometry::{Contents, Quadtree, QuadtreeError, Vector, Visit};
use std::io::{self, Write};

const POINTS: [Vector<f64>; 10] = [
    Vector::new(630.0, 438.0), // A
    Vector::new(715.0, 464.0), // B
    Vector::new(523.0, 519.0), // C
    Vector::new(646.0, 318.0), // D
    Vector::new(434.0, 620.0), // E
    Vector::new(570.0, 489.0), // F
    Vector::new(520.0, 345.0), // G
    Vector::new(459.0, 443.0), // H
    Vector::new(346.0, 405.0), // I
    Vector::new(529.0, 444.0), // J
];

#[derive(Default)]
struct Group {
    count: usize,
    sum: Vector<f64>,
}

fn point(index: usize) -> Result<Vector<f64>, QuadtreeError> {
    POINTS
        .get(index)
        .copied()
        .ok_or(QuadtreeError::InvalidTopology)
}

fn build() -> Result<Quadtree<f64, Group>, QuadtreeError> {
    let mut tree = Quadtree::default();
    tree.rebuild_by(&POINTS, |v| (v.vx, v.vy))?;
    tree.try_summarize(|contents: Contents<'_, Group>| {
        let mut group = Group::default();
        match contents {
            Contents::Leaf(indices) => {
                group.count = indices.len();
                for &index in indices {
                    group.sum += point(index)?;
                }
            }
            Contents::Branch(children) => {
                for child in children.into_iter().flatten() {
                    group.count = group
                        .count
                        .checked_add(child.count)
                        .ok_or(QuadtreeError::InvalidTopology)?;
                    group.sum += child.sum;
                }
            }
        }
        Ok(group)
    })?;
    Ok(tree)
}

fn label(indices: &[usize]) -> Result<String, QuadtreeError> {
    const LABELS: &[u8; POINTS.len()] = b"ABCDEFGHIJ";
    indices
        .iter()
        .map(|&i| {
            LABELS
                .get(i)
                .copied()
                .map(char::from)
                .ok_or(QuadtreeError::InvalidTopology)
        })
        .collect()
}

fn repel(delta: Vector<f64>, count: usize) -> Vector<f64> {
    let distance = delta.vx.hypot(delta.vy);
    if distance == 0.0 {
        return Vector::ZERO;
    }
    // Cap repulsion inside one unit of separation.
    delta * (-30.0 * count as f64 / (distance * distance.max(1.0)))
}

#[derive(Default)]
struct Walk {
    visits: usize,
    sources: Vec<String>,
    velocity: Vector<f64>,
}

fn walk(tree: &Quadtree<f64, Group>, index: usize, theta: f64) -> Result<Walk, QuadtreeError> {
    let target = point(index)?;
    let mut result = Walk::default();
    tree.try_visit(|cell| {
        result.visits += 1;
        if cell.is_leaf() {
            for &other in cell.indices {
                if other != index {
                    result.velocity += repel(point(other)? - target, 1);
                    result.sources.push(label(&[other])?);
                }
            }
            return Ok(Visit::Prune);
        }
        let group = cell.summary;
        let delta = group.sum / group.count as f64 - target;
        // Always open a group containing the target to exclude self-force.
        if !cell.bounds.contains_xy(target.vx, target.vy)
            && cell.bounds.width() < theta * delta.vx.hypot(delta.vy)
        {
            result.velocity += repel(delta, group.count);
            result.sources.push(label(cell.indices)?);
            Ok(Visit::Prune)
        } else {
            Ok(Visit::Descend)
        }
    })?;
    Ok(result)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tree = build()?;
    let mut output = io::stdout().lock();
    for theta in [0.9, 0.0] {
        let result = walk(&tree, 8, theta)?;
        writeln!(
            output,
            "I, theta = {theta:.1} | {} visits | {} contributions ({}) | dv = ({:.6}, {:.6})",
            result.visits,
            result.sources.len(),
            result.sources.join(" "),
            result.velocity.vx,
            result.velocity.vy
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_traversals_follow_d3_quadrant_order() -> Result<(), QuadtreeError> {
        let tree = build()?;
        let root = tree.root().ok_or(QuadtreeError::InvalidTopology)?;
        assert_root(&root);
        let mut order = Vec::new();
        tree.try_visit(|cell| {
            order.push(label(cell.indices)?);
            Ok(Visit::Descend)
        })?;
        let mut after = Vec::new();
        tree.visit_after(|cell| after.push(label(cell.indices)))?;
        let after = after.into_iter().collect::<Result<Vec<_>, _>>()?;
        assert_orders(&order, &after);
        Ok(())
    }

    fn assert_root(root: &irox_geometry::Cell<'_, f64, Group>) {
        assert_eq!(root.bounds.min, Vector::new(346.0, 318.0));
        assert_eq!(root.bounds.max, Vector::new(858.0, 830.0));
        assert_eq!(root.summary.count, 10);
        assert_eq!(root.summary.sum / 10.0, Vector::new(537.2, 448.5));
    }

    fn assert_orders(before: &[String], after: &[String]) {
        assert_eq!(
            before.join(" "),
            "IHGJFCDABE IHGJFC IH I H GJ G J FC F C DAB DA D A B E"
        );
        assert_eq!(
            after.join(" "),
            "I H IH G J GJ F C FC IHGJFC D A DA B DAB E IHGJFCDABE"
        );
    }

    fn assert_walk(result: &Walk, visits: usize, contributions: usize, velocity: Vector<f64>) {
        assert_eq!(result.visits, visits);
        assert_eq!(result.sources.len(), contributions);
        assert!(
            (result.velocity.vx - velocity.vx).abs() < 1e-12,
            "expected {velocity:?}, got {:?}",
            result.velocity
        );
        assert!(
            (result.velocity.vy - velocity.vy).abs() < 1e-12,
            "expected {velocity:?}, got {:?}",
            result.velocity
        );
    }

    fn assert_sources(approx: &Walk, exact: &Walk) {
        assert_eq!(approx.sources.join(" "), "H GJ FC DAB E");
        assert_eq!(exact.sources.join(" "), "H G J F C D A B E");
    }

    #[test]
    fn matches_d3_for_target_i() -> Result<(), QuadtreeError> {
        let tree = build()?;
        let approx = walk(&tree, 8, 0.9)?;
        let exact = walk(&tree, 8, 0.0)?;
        assert_sources(&approx, &exact);
        assert_walk(
            &approx,
            9,
            5,
            Vector::new(-1.1463084080719597, -0.3003003114921316),
        );
        assert_walk(
            &exact,
            17,
            9,
            Vector::new(-1.1112916379701254, -0.2992298480221701),
        );
        Ok(())
    }

    #[test]
    fn opening_every_branch_matches_direct_summation() -> Result<(), QuadtreeError> {
        let tree = build()?;
        for (index, &target) in POINTS.iter().enumerate() {
            let mut direct = Vector::ZERO;
            for (other, &source) in POINTS.iter().enumerate() {
                if index != other {
                    direct += repel(source - target, 1);
                }
            }
            let exact = walk(&tree, index, 0.0)?;
            assert_walk(&exact, 17, 9, direct);
        }
        Ok(())
    }

    #[test]
    fn target_outside_the_snapshot_fails() {
        let result = build().map(|tree| walk(&tree, POINTS.len(), 0.9).err());
        assert_eq!(result, Ok(Some(QuadtreeError::InvalidTopology)));
    }
}
