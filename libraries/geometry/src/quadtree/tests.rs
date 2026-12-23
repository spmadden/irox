// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use super::*;
use crate::{Centroid, Geometry, Point2D};

#[test]
fn fractional_root_grows_to_exclude_the_upper_boundary() -> Result<(), QuadtreeError> {
    let points = [
        Point::<f32>::new_point(-0.2, -1.0),
        Point::new_point(1.0, 0.0),
    ];
    let tree = Quadtree::new(&points)?;
    check_fractional_bounds(tree.root().ok_or(InvalidTopology)?.bounds);
    Ok(())
}

fn check_fractional_bounds(bounds: CellBounds<f32>) {
    assert_eq!(bounds.min, Vector::new(-1.0, -1.0));
    assert_eq!(bounds.max, Vector::new(3.0, 3.0));
    assert_eq!(bounds.centroid(), Point::new_point(1.0, 1.0));
    assert!(bounds.contains_xy(-1.0, -1.0));
    assert!(!bounds.contains_xy(3.0, 0.0));
    assert!(!bounds.contains_xy(0.0, 3.0));
    assert!(!bounds.contains_xy(0.0, f32::NAN));

    let rectangle = Rectangle::from(bounds);
    assert_eq!(rectangle.size, Vector::splat(4.0));
    assert!(rectangle.contains(&Point::new_point(3.0, 0.0)));
}

#[test]
fn splits_share_the_same_representable_boundary() {
    let min = -1.0_f64;
    let max = 18_014_398_509_481_984.0_f64;
    let bounds = CellBounds {
        min: Vector::splat(min),
        max: Vector::splat(max),
    };
    let mid = bounds.midpoint();
    assert_eq!(mid, Vector::splat(min.midpoint(max)));
    for x in [mid.vx.next_down(), mid.vx, mid.vx.next_up()] {
        for y in [mid.vy.next_down(), mid.vy, mid.vy.next_up()] {
            let mut containing = (0..4).filter(|&i| bounds.child(i, mid).contains_xy(x, y));
            let slot = usize::from(x >= mid.vx) + 2 * usize::from(y >= mid.vy);
            assert_eq!(containing.next(), Some(slot));
            assert_eq!(containing.next(), None);
        }
    }

    let large = CellBounds {
        min: Vector::splat(f64::MAX / 2.0),
        max: Vector::splat(f64::MAX),
    };
    assert!(large.midpoint().vx.is_finite());
}

#[test]
fn coincidence_ignores_z_and_m() {
    let first = Point::new_point(-0.0, 3.0);
    let second = Point {
        x: 0.0,
        z: Some(f64::NAN),
        m: Some(45.0),
        ..first
    };
    let mut tree = Quadtree::<f64>::default();
    assert_eq!(tree.rebuild(&[first, second]), Ok(()));
    assert!(tree.root().is_some_and(|root| root.is_leaf()
        && root.indices == [1, 0]
        && root.bounds.contains(&second)));
}

#[test]
fn projections_run_once_and_rebuilds_reuse_storage() {
    let positions = [
        Vector::new(1.0, 0.0),
        Vector::new(0.0, -2.0),
        Vector::new(0.25, 3.0),
    ];
    let mut tree = Quadtree::<f64, usize>::default();
    let mut calls = 0;
    let result = tree.rebuild_by(&positions, |v| {
        calls += 1;
        (v.vx, v.vy)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(calls, positions.len());
    let buffers = |tree: &Quadtree<f64, usize>| {
        (
            tree.current.nodes.as_ptr(),
            tree.current.postorder.as_ptr(),
            tree.current.indices.as_ptr(),
            tree.scratch.as_ptr(),
            tree.positions.as_ptr(),
        )
    };
    let original = buffers(&tree);
    assert_eq!(tree.summarize(|_| 42), Ok(()));
    let saved = tree.clone();
    assert_eq!(
        tree.rebuild_by(&positions, |p| (p.vx, f64::INFINITY)),
        Err(QuadtreeError::NonFinitePoint { index: 0 })
    );
    assert_eq!(tree, saved);
    assert_eq!(tree.rebuild(&[]), Ok(()));
    assert_eq!(tree.rebuild_by(&positions, |p| (p.vx, p.vy)), Ok(()));
    assert_eq!(buffers(&tree), original);
    let result = tree.visit(|cell| {
        assert_eq!(*cell.summary, 0);
        Visit::Descend
    });
    assert_eq!(result, Ok(()));
}

#[test]
fn finite_coordinates_can_exceed_the_available_extent() {
    for x in [f32::MAX, f32::INFINITY] {
        let result = Quadtree::new(&[Point::new_point(x, 0.0)]);
        let expected = if x.is_finite() {
            QuadtreeError::ExtentOverflow
        } else {
            QuadtreeError::NonFinitePoint { index: 0 }
        };
        assert_eq!(result, Err(expected));
    }
    let points = [
        Point::new_point(-f64::MAX, 0.0),
        Point::new_point(f64::MAX, 0.0),
    ];
    assert_eq!(Quadtree::new(&points), Err(QuadtreeError::ExtentOverflow));
}

fn small_tree() -> Quadtree<f64> {
    let mut tree = Quadtree::default();
    let points = [Point::new_point(0.0, 0.0), Point::new_point(1.0, 1.0)];
    assert_eq!(tree.rebuild(&points), Ok(()));
    tree
}

#[test]
fn a_new_rebuild_discards_interrupted_work() {
    let mut tree = small_tree();
    // Simulate an interrupted projection and partially built replacement.
    tree.positions.push(Vector::new(99.0, 99.0));
    tree.pending = tree.current.clone();
    let point = Point::new_point(-2.0, 4.0);
    assert_eq!(tree.rebuild(&[point]), Ok(()));
    assert_eq!(tree.len(), 1);
    assert!(tree.root().is_some_and(|root| {
        root.is_leaf() && root.indices == [0] && root.bounds.contains(&point)
    }));
}

#[test]
fn invalid_cell_ranges_and_order_entries_are_reported() {
    let mut tree = small_tree();
    tree.current.indices.clear();
    assert_eq!(tree.visit(|_| Visit::Descend), Err(InvalidTopology));
    assert_eq!(tree.visit_after(|_| ()), Err(InvalidTopology));
    assert_eq!(tree.summarize(|_| ()), Err(InvalidTopology));

    let mut tree = small_tree();
    tree.current.postorder.fill(usize::MAX);
    assert_eq!(tree.visit_after(|_| ()), Err(InvalidTopology));
    assert_eq!(tree.summarize(|_| ()), Err(InvalidTopology));
}

#[test]
fn invalid_prune_links_cannot_loop_or_skip_past_the_tree() {
    let mut tree = small_tree();
    for end in [0, usize::MAX] {
        for node in &mut tree.current.nodes {
            node.subtree_end = end;
        }
        let mut calls = 0;
        let result = tree.visit(|_| {
            calls += 1;
            assert_eq!(calls, 1);
            Visit::Prune
        });
        assert_eq!(result, Err(InvalidTopology));
    }
}

#[test]
fn invalid_children_are_not_treated_as_empty_quadrants() {
    let mut tree = small_tree();
    for node in &mut tree.current.nodes {
        for child in node.children.iter_mut().flatten() {
            *child = NonZeroUsize::MAX;
        }
    }
    let result = tree.summarize(|cell| assert!(matches!(cell, Contents::Leaf(_))));
    assert_eq!(result, Err(InvalidTopology));
}

#[test]
fn fallible_callbacks_stop_on_the_first_error() {
    let mut tree = small_tree();
    let mut calls = 0;
    let result = tree.try_visit(|_| {
        calls += 1;
        Err(InvalidTopology)
    });
    assert_eq!(result, Err(InvalidTopology));
    assert_eq!(calls, 1);

    let result = tree.try_summarize(|_| {
        calls += 1;
        Err(InvalidTopology)
    });
    assert_eq!(result, Err(InvalidTopology));
    assert_eq!(calls, 2);
}

#[test]
fn failed_reservation_keeps_the_previous_snapshot() {
    let mut tree = small_tree();
    let saved = tree.clone();
    // The zero-sized input needs no allocation, but its projected points
    // would exceed the maximum representable Vec capacity.
    let items = alloc::vec![(); usize::MAX];
    assert_eq!(tree.rebuild_by(&items, |()| (0.0, 0.0)), Err(Capacity));
    assert_eq!(tree, saved);
}
