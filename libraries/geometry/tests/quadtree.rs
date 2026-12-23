// SPDX-License-Identifier: MIT AND ISC
// Copyright 2026 IROX Contributors
// D3 quadtree fixtures and traversal results are covered by LICENSE-ISC.

#![cfg(feature = "alloc")]

#[cfg(test)]
mod tests {
    use irox_geometry::{Contents, Point, Point2D, Quadtree, QuadtreeError, Visit};

    fn point(x: f64, y: f64) -> Point<f64> {
        Point::new_point(x, y)
    }

    #[test]
    fn midpoint_ties_go_right_and_down_and_leave_empty_slots() -> Result<(), QuadtreeError> {
        let points = [point(1.0, 1.0), point(0.0, 1.0), point(1.0, 0.0)];
        let mut tree = Quadtree::<f64, usize>::build(&points)?;
        assert_quadrants(&mut tree);
        Ok(())
    }

    fn assert_quadrants(tree: &mut Quadtree<f64, usize>) {
        let result = tree.try_summarize(|contents| match contents {
            Contents::Leaf(indices) => {
                assert_eq!(indices.len(), 1);
                indices
                    .first()
                    .copied()
                    .ok_or(QuadtreeError::InvalidTopology)
            }
            Contents::Branch(children) => {
                assert_eq!(
                    children.map(Option::<&usize>::copied),
                    [None, Some(2), Some(1), Some(0)]
                );
                Ok(3)
            }
        });
        assert_eq!(result, Ok(()));
        assert_eq!(
            tree.root().map(|cell| cell.indices),
            Some([2, 1, 0].as_slice())
        );
    }

    #[test]
    fn coincident_points_keep_their_indices_newest_first() {
        let same = point(0.25, 0.25);
        let mut tree = Quadtree::<f64>::default();
        assert_eq!(tree.rebuild(&vec![same; 1000]), Ok(()));
        assert!(tree.root().is_some_and(|root| {
            root.is_leaf() && root.indices.iter().copied().eq((0..1000).rev())
        }));

        assert_eq!(tree.rebuild(&[same, point(0.75, 0.75), same]), Ok(()));
        let mut leaves = Vec::new();
        let result = tree.visit_after(|cell| {
            if cell.is_leaf() {
                leaves.push(cell.indices);
            }
        });
        assert_eq!(result, Ok(()));
        assert_eq!(leaves, [[2, 0].as_slice(), &[1]]);
    }

    #[test]
    fn distinct_points_share_a_leaf_at_the_depth_or_precision_limit() -> Result<(), QuadtreeError> {
        for points in [
            [point(0.0, 0.0), point(f64::from_bits(1), 0.0)],
            [point(1e25, 0.0), point(1e25, 1.0)],
        ] {
            let tree = Quadtree::<f64>::new(&points)?;
            assert_single_leaf(&tree, &points);
        }
        Ok(())
    }

    fn assert_single_leaf(tree: &Quadtree<f64>, points: &[Point<f64>]) {
        let mut visits = 0;
        let mut leaves = 0;
        let result = tree.visit(|cell| {
            visits += 1;
            assert!(points.iter().all(|p| cell.bounds.contains(p)));
            if cell.is_leaf() {
                leaves += 1;
                assert_eq!(cell.indices, [1, 0]);
            }
            Visit::Descend
        });
        assert_eq!(result, Ok(()));
        assert_eq!(leaves, 1);
        assert!(visits <= 65);
    }

    #[test]
    fn only_successful_rebuilds_reset_summaries() {
        let mut tree = Quadtree::<f64, usize>::default();
        assert_eq!(tree.rebuild(&[point(0.0, 0.0), point(1.0, 1.0)]), Ok(()));
        assert_eq!(tree.summarize(|_| 42), Ok(()));
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                tree.rebuild(&[point(2.0, 3.0), point(0.0, invalid)]),
                Err(QuadtreeError::NonFinitePoint { index: 1 })
            );
        }
        assert_eq!(
            tree.rebuild(&[point(f64::MAX, 0.0)]),
            Err(QuadtreeError::ExtentOverflow)
        );
        assert_eq!(tree.len(), 2);
        let mut seen = Vec::new();
        let result = tree.visit_after(|cell| {
            assert_eq!(*cell.summary, 42);
            seen.push(cell.indices);
        });
        assert_eq!(result, Ok(()));
        assert_eq!(seen, [[0].as_slice(), &[1], &[0, 1]]);

        assert_eq!(tree.rebuild(&[point(100.0, 200.0)]), Ok(()));
        assert_eq!(tree.root().map(|cell| *cell.summary), Some(0));
        assert_eq!(tree.rebuild(&[]), Ok(()));
        assert!(tree.is_empty());
        assert!(tree.root().is_none());
        let mut callbacks = 0;
        assert_eq!(
            tree.summarize(|_| {
                callbacks += 1;
                0
            }),
            Ok(())
        );
        assert_eq!(
            tree.visit(|_| {
                callbacks += 1;
                Visit::Descend
            }),
            Ok(())
        );
        assert_eq!(tree.visit_after(|_| callbacks += 1), Ok(()));
        assert_eq!(callbacks, 0);
    }

    #[test]
    fn pruning_partitions_every_rebuilt_grid_without_losing_indices() {
        let mut tree = Quadtree::<f64, usize>::default();
        for side in [2, 101, 9, 64] {
            let points: Vec<_> = (0..side * side)
                .map(|i| point(f64::from(i % side) - 0.5, f64::from(i / side)))
                .collect();
            assert_eq!(tree.rebuild(&points), Ok(()));
            let result = tree.summarize(|contents| match contents {
                Contents::Leaf(indices) => indices.len(),
                Contents::Branch(children) => children.into_iter().flatten().sum(),
            });
            assert_eq!(result, Ok(()));
            let mut seen = Vec::new();
            let result = tree.visit(|cell| {
                assert_eq!(*cell.summary, cell.indices.len());
                if *cell.summary > 4 {
                    return Visit::Descend;
                }
                for &i in cell.indices {
                    assert!(points.get(i).is_some_and(|p| cell.bounds.contains(p)));
                    seen.push(i);
                }
                Visit::Prune
            });
            assert_eq!(result, Ok(()));
            seen.sort_unstable();
            assert!(seen.into_iter().eq(0..points.len()));
        }
    }
}
