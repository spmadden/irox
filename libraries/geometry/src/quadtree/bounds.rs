// SPDX-License-Identifier: MIT AND ISC
// Copyright 2026 IROX Contributors

use super::QuadtreeError;
use crate::{Centroid, Point, Point2D, Rectangle, Vector, Vector2D};
use irox_tools::FloatIsh;

/// Half-open XY bounds. The minimum corner is included and the maximum is excluded.
///
/// Both corners are stored explicitly so adjacent cells share the exact same
/// boundary, even when reconstructing an endpoint from a width would round.
/// Centroids and subdivision use the midpoint of each pair of endpoints
/// converted to `f64`, then rounded back to the coordinate type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellBounds<T: FloatIsh> {
    pub min: Vector<T>,
    pub max: Vector<T>,
}

impl<T: FloatIsh> CellBounds<T> {
    #[must_use]
    pub fn width(&self) -> T {
        self.max.vx - self.min.vx
    }

    #[must_use]
    pub fn height(&self) -> T {
        self.max.vy - self.min.vy
    }

    #[must_use]
    pub fn contains<P: Point2D<T>>(&self, point: &P) -> bool {
        self.contains_xy(point.x(), point.y())
    }

    #[must_use]
    pub fn contains_xy(&self, x: T, y: T) -> bool {
        self.min.vx <= x && x < self.max.vx && self.min.vy <= y && y < self.max.vy
    }

    pub(super) fn enclosing(points: &[Vector<T>]) -> Result<Option<Self>, QuadtreeError> {
        let Some(&first) = points.first() else {
            return Ok(None);
        };
        let mut min = first;
        let mut max = first;
        for (index, p) in points.iter().enumerate() {
            if !p.vx.is_finite() || !p.vy.is_finite() {
                return Err(QuadtreeError::NonFinitePoint { index });
            }
            min.vx = min.vx.min(p.vx);
            min.vy = min.vy.min(p.vy);
            max.vx = max.vx.max(p.vx);
            max.vy = max.vy.max(p.vy);
        }

        // Double a unit square until even the largest coordinate is strictly
        // inside the open upper bound.
        let min = Vector::new(min.vx.floor(), min.vy.floor());
        let mut side = T::ONE;
        // f64 is the widest supported coordinate. Bound the work even if a
        // custom FloatIsh implementation stops growing before it overflows.
        for _ in 0..f64::MAX_EXP {
            let limit = T::MAX_VALUE - side;
            if min.vx > limit || min.vy > limit {
                return Err(QuadtreeError::ExtentOverflow);
            }
            let upper = min + Vector::splat(side);
            if !upper.vx.is_finite() || !upper.vy.is_finite() {
                return Err(QuadtreeError::ExtentOverflow);
            }
            if upper.vx > max.vx && upper.vy > max.vy {
                return Ok(Some(Self { min, max: upper }));
            }
            if side > limit {
                return Err(QuadtreeError::ExtentOverflow);
            }
            side += side;
        }
        Err(QuadtreeError::ExtentOverflow)
    }

    pub(super) fn midpoint(&self) -> Vector<T> {
        let middle = |a: T, b: T| T::from_f64(a.to_f64().midpoint(b.to_f64()));
        Vector::new(
            middle(self.min.vx, self.max.vx),
            middle(self.min.vy, self.max.vy),
        )
    }

    pub(super) fn child(&self, slot: usize, mid: Vector<T>) -> Self {
        let mut bounds = *self;
        if slot == 0 || slot == 2 {
            bounds.max.vx = mid.vx;
        } else {
            bounds.min.vx = mid.vx;
        }
        if slot < 2 {
            bounds.max.vy = mid.vy;
        } else {
            bounds.min.vy = mid.vy;
        }
        bounds
    }
}

impl<T: FloatIsh> Centroid<T> for CellBounds<T> {
    fn centroid(&self) -> Point<T> {
        self.midpoint().to_point()
    }
}

impl<T: FloatIsh> From<CellBounds<T>> for Rectangle<T> {
    /// Converts the extent to a closed rectangle for use with other geometry.
    fn from(bounds: CellBounds<T>) -> Self {
        Self {
            min: bounds.min.to_point(),
            size: bounds.max - bounds.min,
        }
    }
}
