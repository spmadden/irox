// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Shared inputs and spatial queries for the integration tests and Criterion.

pub mod clouds;
pub use irox_geometry::network_fixtures as networks;

use irox_geometry::{CellBounds, Contents, Quadtree, QuadtreeError, Vector, Visit};
use QuadtreeError::InvalidTopology;

// A cell already exposes its population through indices.len(). Store just
// the sum needed for the center of an equal-weight group.
pub type Tree = Quadtree<f64, Vector<f64>>;

pub fn summarize(tree: &mut Tree, positions: &[Vector<f64>]) -> Result<(), QuadtreeError> {
    tree.try_summarize(|contents| match contents {
        Contents::Leaf(ids) => ids.iter().try_fold(Vector::ZERO, |sum, &i| {
            Ok(sum + *positions.get(i).ok_or(InvalidTopology)?)
        }),
        Contents::Branch(children) => Ok(children
            .into_iter()
            .flatten()
            .fold(Vector::ZERO, |sum, &v| sum + v)),
    })
}

/// Count visited cells and represented sources for one Barnes-Hut traversal.
/// Open the target's own cell and inspect every member of a terminal bucket.
pub fn walk(
    tree: &Tree,
    index: usize,
    target: Vector<f64>,
) -> Result<(usize, usize), QuadtreeError> {
    let mut visited = 0;
    let mut sources = 0;
    tree.visit(|cell| {
        visited += 1;
        if cell.is_leaf() {
            sources += cell.indices.iter().filter(|&&i| i != index).count();
            return Visit::Prune;
        }
        let n = cell.indices.len();
        let d = *cell.summary / n as f64 - target;
        if !cell.bounds.contains_xy(target.vx, target.vy)
            && cell.bounds.width() < 0.9 * d.vx.hypot(d.vy)
        {
            sources += n;
            Visit::Prune
        } else {
            Visit::Descend
        }
    })?;
    Ok((visited, sources))
}

/// Collect visible node IDs. Entirely visible cells need no per-point checks.
pub fn visible(
    tree: &Tree,
    positions: &[Vector<f64>],
    view: CellBounds<f64>,
    ids: &mut Vec<usize>,
) -> Result<(), QuadtreeError> {
    ids.clear();
    if tree.len() != positions.len() {
        return Err(InvalidTopology);
    }
    tree.try_visit(|cell| {
        let b = cell.bounds;
        if b.max.vx <= view.min.vx
            || b.min.vx >= view.max.vx
            || b.max.vy <= view.min.vy
            || b.min.vy >= view.max.vy
        {
            return Ok(Visit::Prune);
        }
        if view.min.vx <= b.min.vx
            && b.max.vx <= view.max.vx
            && view.min.vy <= b.min.vy
            && b.max.vy <= view.max.vy
        {
            ids.extend_from_slice(cell.indices);
            return Ok(Visit::Prune);
        }
        if cell.is_leaf() {
            for &i in cell.indices {
                let p = positions.get(i).ok_or(InvalidTopology)?;
                if view.contains_xy(p.vx, p.vy) {
                    ids.push(i);
                }
            }
        }
        Ok(Visit::Descend)
    })
}
