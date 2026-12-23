// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors

//! A two-dimensional point index for repeated queries of a position snapshot.

use crate::{Point, Rectangle, Vector};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt::{Display, Formatter};
use core::num::NonZeroUsize;
use core::ops::Range;
use irox_tools::FloatIsh;
use QuadtreeError::{Capacity, InvalidTopology};

mod bounds;
pub use bounds::CellBounds;
#[cfg(test)]
mod tests;

/// Boxed split representation retained for compatibility with earlier releases.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SplitNode<T: FloatIsh, V: Clone> {
    center: Point<T>,
    bounds: Rectangle<T>,
    element_count: usize,
    nw: Box<QuadtreeNode<T, V>>,
    ne: Box<QuadtreeNode<T, V>>,
    sw: Box<QuadtreeNode<T, V>>,
    se: Box<QuadtreeNode<T, V>>,
}
/// Legacy value-carrying node. [`Quadtree`] traversals expose borrowed [`Cell`]s.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum QuadtreeNode<T: FloatIsh, V: Clone> {
    #[default]
    Empty,
    Split(SplitNode<T, V>),
    Values {
        values: Vec<V>,
    },
}

/// An error building or accessing a quadtree snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuadtreeError {
    /// A coordinate at the given input index is infinite or NaN.
    NonFinitePoint { index: usize },
    /// No representable power-of-two square encloses the input.
    ExtentOverflow,
    /// Storage for the snapshot or its working buffers could not be reserved.
    Capacity,
    /// A cell, child link or index range is inconsistent with the snapshot.
    InvalidTopology,
}

impl Display for QuadtreeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NonFinitePoint { index } => write!(f, "non-finite coordinates at index {index}"),
            Self::ExtentOverflow => f.write_str("quadtree extent exceeds the coordinate range"),
            Capacity => f.write_str("unable to reserve quadtree storage"),
            InvalidTopology => f.write_str("invalid quadtree cell or index range"),
        }
    }
}
impl core::error::Error for QuadtreeError {}

/// How a top-down walk should continue after visiting a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visit {
    /// Walk the occupied children in quadrant order.
    Descend,
    /// Skip this cell's entire subtree.
    Prune,
}

/// Inputs to a bottom-up reduction over occupied cells.
#[derive(Debug)]
pub enum Contents<'a, S> {
    /// All input indices in a leaf, newest first.
    Leaf(&'a [usize]),
    /// Child summaries in low-X/low-Y, high-X/low-Y, low-X/high-Y,
    /// high-X/high-Y order. Empty quadrants have no summary.
    Branch([Option<&'a S>; 4]),
}

/// Borrowed view of one occupied cell in a [`Quadtree`].
#[derive(Debug)]
pub struct Cell<'a, T: FloatIsh, S> {
    pub bounds: CellBounds<T>,
    /// All input indices in this subtree, in leaf traversal order.
    pub indices: &'a [usize],
    /// The latest reduction result, initially the default value.
    pub summary: &'a S,
    leaf: bool,
}

impl<T: FloatIsh, S> Cell<'_, T, S> {
    /// At the depth or precision limit a leaf may contain distinct positions.
    #[must_use]
    pub fn is_leaf(&self) -> bool {
        self.leaf
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Node<T: FloatIsh, S> {
    bounds: CellBounds<T>,
    points: Range<usize>,
    // Index zero is always the root, so an optional child fits in one word.
    children: [Option<NonZeroUsize>; 4],
    subtree_end: usize,
    summary: S,
}

impl<T: FloatIsh, S> Node<T, S> {
    fn is_leaf(&self) -> bool {
        self.children.iter().all(Option::is_none)
    }

    fn indices<'a>(&self, indices: &'a [usize]) -> Result<&'a [usize], QuadtreeError> {
        indices
            .get(self.points.clone())
            .filter(|ids| !ids.is_empty())
            .ok_or(InvalidTopology)
    }

    fn cell<'a>(&'a self, indices: &'a [usize]) -> Cell<'a, T, S> {
        Cell {
            bounds: self.bounds,
            indices,
            summary: &self.summary,
            leaf: self.is_leaf(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
struct Snapshot<T: FloatIsh, S> {
    // A subtree is one contiguous run starting at its parent.
    nodes: Vec<Node<T, S>>,
    postorder: Vec<usize>,
    indices: Vec<usize>,
}

/// A reusable index of XY positions with one optional summary per occupied cell.
///
/// Indices refer to the original input order. Keep the order and positions fixed
/// while using a snapshot. Rebuilding resets summaries and reuses the buffers.
/// A failed rebuild leaves the previous snapshot intact. Repeated rebuilds
/// retain two sets of node and index buffers so the current tree can stay
/// available until its replacement is complete.
///
/// Bounds start at the floored minimum and grow by powers of two. Midpoint
/// ties go to the high side on each axis. Leaves keep every index, including
/// coincident points and positions that cannot be split within 64 levels.
///
/// Use `f32` or `f64` for coordinates. Other implementations of [`FloatIsh`]
/// must support finite, ordered arithmetic and conversion through `f64` for
/// computing cell midpoints. Fixed-point coordinates are untested.
///
/// ```
/// use irox_geometry::{Contents, Quadtree, Vector, Visit};
///
/// let positions = [Vector::new(-0.5, 1.0), Vector::new(0.5, 1.0)];
/// let mut tree = Quadtree::<f64, usize>::default();
/// tree.rebuild_by(&positions, |v| (v.vx, v.vy))?;
/// tree.summarize(|contents| match contents {
///     Contents::Leaf(indices) => indices.len(),
///     Contents::Branch(children) => children.into_iter().flatten().sum(),
/// })?;
/// tree.visit(|cell| {
///     assert_eq!(*cell.summary, 2);
///     Visit::Prune
/// })?;
/// # Ok::<(), irox_geometry::QuadtreeError>(())
/// ```
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Quadtree<T: FloatIsh, S = ()> {
    current: Snapshot<T, S>,
    // Build separately so even a late failure preserves the previous tree.
    pending: Snapshot<T, S>,
    scratch: Vec<usize>,
    positions: Vec<Vector<T>>,
}

impl<T: FloatIsh> Quadtree<T> {
    /// Construct an index without per-cell summaries.
    pub fn new(points: &[Point<T>]) -> Result<Self, QuadtreeError> {
        Self::build(points)
    }
}

impl<T: FloatIsh, S: Default> Quadtree<T, S> {
    /// Construct an index with default summaries.
    pub fn build(points: &[Point<T>]) -> Result<Self, QuadtreeError> {
        let mut tree = Self::default();
        tree.rebuild(points)?;
        Ok(tree)
    }

    /// Replace the index using the XY components of each point.
    pub fn rebuild(&mut self, points: &[Point<T>]) -> Result<(), QuadtreeError> {
        self.rebuild_by(points, |p| (p.x, p.y))
    }

    /// Project each item once into reusable XY storage. Only the indices and
    /// cell data remain in use after construction.
    pub fn rebuild_by<P, F>(&mut self, items: &[P], mut xy: F) -> Result<(), QuadtreeError>
    where
        F: FnMut(&P) -> (T, T),
    {
        // A caller may have caught an unwind from a previous projection or
        // summary initializer before that rebuild could clean up.
        self.clear_pending();
        self.positions
            .try_reserve(items.len())
            .map_err(|_| Capacity)?;
        self.positions.extend(items.iter().map(|item| {
            let (x, y) = xy(item);
            Vector::new(x, y)
        }));
        let result = self.pending.build(&self.positions, &mut self.scratch);
        if result.is_ok() {
            core::mem::swap(&mut self.current, &mut self.pending);
        }
        // Drop old summaries immediately, keeping the buffers for the next rebuild.
        self.clear_pending();
        result
    }

    fn clear_pending(&mut self) {
        self.pending.nodes.clear();
        self.pending.indices.clear();
        self.pending.postorder.clear();
        self.positions.clear();
        self.scratch.clear();
    }
}

impl<T: FloatIsh, S: Default> Snapshot<T, S> {
    fn build(
        &mut self,
        positions: &[Vector<T>],
        scratch: &mut Vec<usize>,
    ) -> Result<(), QuadtreeError> {
        let Some(bounds) = CellBounds::enclosing(positions)? else {
            return Ok(());
        };
        let n = positions.len();
        self.indices.try_reserve(n).map_err(|_| Capacity)?;
        scratch.try_reserve(n).map_err(|_| Capacity)?;
        self.indices.extend(0..n);
        scratch.resize(n, 0);
        self.build_cell(bounds, 0..n, 0, positions, scratch)?;
        Ok(())
    }

    fn build_cell(
        &mut self,
        bounds: CellBounds<T>,
        range: Range<usize>,
        depth: usize,
        positions: &[Vector<T>],
        scratch: &mut [usize],
    ) -> Result<usize, QuadtreeError> {
        const MAX_DEPTH: usize = 64;
        let indices = self.indices.get_mut(range.clone()).ok_or(InvalidTopology)?;
        let first = indices
            .first()
            .and_then(|&i| positions.get(i))
            .ok_or(InvalidTopology)?;
        let index = self.nodes.len();
        self.nodes.try_reserve(1).map_err(|_| Capacity)?;
        self.nodes.push(Node {
            bounds,
            points: range.clone(),
            children: [None; 4],
            subtree_end: index + 1,
            summary: S::default(),
        });

        if indices.len() > 1 {
            let mid = bounds.midpoint();
            let can_split = depth < MAX_DEPTH
                && bounds.min.vx < mid.vx
                && mid.vx < bounds.max.vx
                && bounds.min.vy < mid.vy
                && mid.vy < bounds.max.vy;
            if !can_split || indices.iter().all(|&i| positions.get(i) == Some(first)) {
                // Retain all identities at the depth or precision limit.
                indices.reverse();
            } else {
                let ranges = Self::partition(indices, range.start, mid, positions, scratch)?;
                let mut children = [None; 4];
                for (slot, (child, points)) in children.iter_mut().zip(ranges).enumerate() {
                    if !points.is_empty() {
                        let id = self.build_cell(
                            bounds.child(slot, mid),
                            points,
                            depth + 1,
                            positions,
                            scratch,
                        )?;
                        *child = Some(NonZeroUsize::new(id).ok_or(InvalidTopology)?);
                    }
                }
                let end = self.nodes.len();
                let node = self.nodes.get_mut(index).ok_or(InvalidTopology)?;
                node.children = children;
                node.subtree_end = end;
            }
        }
        self.postorder.try_reserve(1).map_err(|_| Capacity)?;
        self.postorder.push(index);
        Ok(index)
    }

    // Count each quadrant, then scatter indices stably into adjacent runs.
    fn partition(
        indices: &mut [usize],
        start: usize,
        mid: Vector<T>,
        positions: &[Vector<T>],
        scratch: &mut [usize],
    ) -> Result<[Range<usize>; 4], QuadtreeError> {
        let slot = |i: usize| {
            let p = positions.get(i).ok_or(InvalidTopology)?;
            Ok(usize::from(p.vx >= mid.vx) + 2 * usize::from(p.vy >= mid.vy))
        };
        let mut counts = [0; 4];
        for &i in indices.iter() {
            *counts.get_mut(slot(i)?).ok_or(InvalidTopology)? += 1;
        }
        let mut offset = start;
        let mut children = [0..0, 0..0, 0..0, 0..0];
        for (child, count) in children.iter_mut().zip(counts) {
            let end = offset.checked_add(count).ok_or(InvalidTopology)?;
            *child = offset..end;
            offset = end;
        }
        let mut remaining = children.clone();
        for &i in indices.iter() {
            let dest = remaining
                .get_mut(slot(i)?)
                .and_then(Iterator::next)
                .ok_or(InvalidTopology)?;
            *scratch.get_mut(dest).ok_or(InvalidTopology)? = i;
        }
        let ordered = scratch.get(start..offset).ok_or(InvalidTopology)?;
        for (dest, &id) in indices.iter_mut().zip(ordered) {
            *dest = id;
        }
        Ok(children)
    }
}

impl<T: FloatIsh, S> Quadtree<T, S> {
    /// Number of indexed points, including duplicates.
    #[must_use]
    pub fn len(&self) -> usize {
        self.current.indices.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.current.indices.is_empty()
    }

    /// The root spans the whole snapshot, or is absent for an empty tree.
    #[must_use]
    pub fn root(&self) -> Option<Cell<'_, T, S>> {
        self.current
            .nodes
            .first()
            .map(|root| root.cell(&self.current.indices))
    }

    fn view<'a>(&'a self, node: &'a Node<T, S>) -> Result<Cell<'a, T, S>, QuadtreeError> {
        Ok(node.cell(node.indices(&self.current.indices)?))
    }

    /// Compute one summary per occupied cell, children before parents.
    pub fn summarize<F: FnMut(Contents<'_, S>) -> S>(
        &mut self,
        mut reduce: F,
    ) -> Result<(), QuadtreeError> {
        self.try_summarize(|contents| Ok(reduce(contents)))
    }

    /// Like [`Self::summarize`] with a fallible reduction. On error, cells already
    /// reduced retain their new summaries. Run a full reduction before using them.
    pub fn try_summarize<F>(&mut self, mut reduce: F) -> Result<(), QuadtreeError>
    where
        F: FnMut(Contents<'_, S>) -> Result<S, QuadtreeError>,
    {
        let tree = &mut self.current;
        if tree.postorder.len() != tree.nodes.len() {
            return Err(InvalidTopology);
        }
        for &index in &tree.postorder {
            let node = tree.nodes.get(index).ok_or(InvalidTopology)?;
            let contents = if node.is_leaf() {
                Contents::Leaf(node.indices(&tree.indices)?)
            } else {
                let mut summaries = [None; 4];
                for (summary, child) in summaries.iter_mut().zip(node.children) {
                    if let Some(child) = child {
                        let id = child.get();
                        if id <= index || id >= node.subtree_end {
                            return Err(InvalidTopology);
                        }
                        *summary = Some(&tree.nodes.get(id).ok_or(InvalidTopology)?.summary);
                    }
                }
                Contents::Branch(summaries)
            };
            let summary = reduce(contents)?;
            tree.nodes.get_mut(index).ok_or(InvalidTopology)?.summary = summary;
        }
        Ok(())
    }

    /// Visit parents before children, skipping pruned subtrees in constant time.
    /// The walk allocates no storage and borrows the tree immutably.
    pub fn visit<'a, F: FnMut(Cell<'a, T, S>) -> Visit>(
        &'a self,
        mut visitor: F,
    ) -> Result<(), QuadtreeError> {
        self.try_visit(|cell| Ok(visitor(cell)))
    }

    /// Like [`Self::visit`], stopping immediately if the visitor returns an error.
    pub fn try_visit<'a, F>(&'a self, mut visitor: F) -> Result<(), QuadtreeError>
    where
        F: FnMut(Cell<'a, T, S>) -> Result<Visit, QuadtreeError>,
    {
        let nodes = &self.current.nodes;
        let mut index = 0;
        while let Some(node) = nodes.get(index) {
            index = match visitor(self.view(node)?)? {
                Visit::Descend => index + 1,
                Visit::Prune if node.subtree_end > index && node.subtree_end <= nodes.len() => {
                    node.subtree_end
                }
                Visit::Prune => return Err(InvalidTopology),
            };
        }
        Ok(())
    }

    /// Visit children before their parents in the same order as [`Self::summarize`].
    pub fn visit_after<'a, F: FnMut(Cell<'a, T, S>)>(
        &'a self,
        mut visitor: F,
    ) -> Result<(), QuadtreeError> {
        let tree = &self.current;
        if tree.postorder.len() != tree.nodes.len() {
            return Err(InvalidTopology);
        }
        for &index in &tree.postorder {
            let node = tree.nodes.get(index).ok_or(InvalidTopology)?;
            visitor(self.view(node)?);
        }
        Ok(())
    }
}
