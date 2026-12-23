// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use crate::geometry::{Centroid, Geometry};
use crate::{Point, Vector, Vector2D};
use core::cmp::Ordering;
use core::ops::{Div, Sub};
use irox_tools::{FloatIsh, MaxValue, Zero};

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Rectangle<T: FloatIsh> {
    pub min: Point<T>,
    pub size: Vector<T>,
}

impl<T: FloatIsh> Rectangle<T> {
    pub const EMPTY: Rectangle<T> = Rectangle {
        min: Point::MAX_VALUE,
        size: Vector::splat(T::MIN_VALUE),
    };
}
impl<T: FloatIsh> Zero for Rectangle<T> {
    const ZERO: Self = Rectangle {
        min: Point::ZERO,
        size: Vector::ZERO,
    };
}

impl<T: FloatIsh> Rectangle<T> {
    /// Returns the normalized position of the point. For a rectangle with
    /// nonzero width and height, the minimum corner maps to `[0, 0]` and
    /// the maximum corner maps to `[1, 1]`.
    #[must_use]
    pub fn normalized_point(&self, pnt: &Point<T>) -> Vector<T> {
        (*pnt - self.min) / self.size
    }

    #[must_use]
    pub fn far_point(&self) -> Point<T> {
        self.min + self.size
    }

    #[must_use]
    pub fn far_x(&self) -> Point<T> {
        self.min + Vector::new(self.size.vx, T::ZERO)
    }

    #[must_use]
    pub fn far_y(&self) -> Point<T> {
        self.min + Vector::new(T::ZERO, self.size.vy)
    }

    #[must_use]
    pub fn max_x(&self) -> T {
        self.far_point().x
    }

    #[must_use]
    pub fn max_y(&self) -> T {
        self.far_point().y
    }
    pub fn add_point(&mut self, point: Point<T>) {
        let xc = self.min.x.partial_cmp(&point.x).unwrap_or(Ordering::Equal);
        if matches!(xc, Ordering::Greater) {
            self.size.vx += self.min.x - point.x;
            self.min.x = point.x;
        }
        let yc = self.min.y.partial_cmp(&point.y).unwrap_or(Ordering::Equal);
        if matches!(yc, Ordering::Greater) {
            self.size.vy += self.min.y - point.y;
            self.min.y = point.y;
        }
        let farpoint = self.far_point();
        let xc = farpoint.x.partial_cmp(&point.x).unwrap_or(Ordering::Equal);
        if matches!(xc, Ordering::Less) {
            self.size.vx += point.x - farpoint.x;
        }
        let yc = farpoint.y.partial_cmp(&point.y).unwrap_or(Ordering::Equal);
        if matches!(yc, Ordering::Less) {
            self.size.vy += point.y - farpoint.y;
        }
    }

    #[cfg(feature = "alloc")]
    #[must_use]
    pub fn to_polygon(&self) -> crate::Polygon<T> {
        let mut out = crate::Polygon::empty();
        out.add_point(self.min);
        out.add_point(self.far_x());
        out.add_point(self.far_point());
        out.add_point(self.far_y());
        out
    }
}

impl<T: FloatIsh> Centroid<T> for Rectangle<T> {
    fn centroid(&self) -> Point<T> {
        self.min + self.size * T::from_f64(0.5)
    }
}

impl<T: FloatIsh> Geometry<T> for Rectangle<T> {
    /// Includes both edges on each axis, even for a point or line rectangle.
    fn contains(&self, point: &Point<T>) -> bool {
        let max = self.far_point();
        self.min.x <= point.x && point.x <= max.x && self.min.y <= point.y && point.y <= max.y
    }

    fn distance_to(&self, _point: &Point<T>) -> T {
        todo!()
    }

    fn intersects(&self, _point: &Point<T>) -> bool {
        todo!()
    }

    fn bounding_rectangle(&self) -> Rectangle<T> {
        *self
    }
}

impl<T: FloatIsh> Div<T> for Rectangle<T> {
    type Output = Rectangle<T>;

    fn div(self, rhs: T) -> Self::Output {
        Self {
            min: (self.min.to_vector() / rhs).to_point(),
            size: self.size / rhs,
        }
    }
}
impl<T: FloatIsh> Sub<Vector<T>> for Rectangle<T> {
    type Output = Rectangle<T>;

    fn sub(self, rhs: Vector<T>) -> Self::Output {
        Self {
            min: (self.min - rhs.to_point()).to_point(),
            size: self.size - rhs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point2D;

    #[test]
    fn containment_checks_both_axes_and_includes_the_boundary() {
        let rect = Rectangle {
            min: Point::<f64>::new_point(0.0, 0.0),
            size: Vector::ONE,
        };
        for (x, y) in [
            (0.5, 2.0),
            (0.5, -4.0),
            (-0.1, 0.5),
            (2.0, 0.5),
            (0.5, f64::NAN),
        ] {
            assert!(
                !rect.contains(&Point::new_point(x, y)),
                "outside ({x}, {y})"
            );
        }
        for (x, y) in [(0.0, 0.0), (0.5, 1.0), (1.0, 0.5), (1.0, 1.0)] {
            assert!(
                rect.contains(&Point::new_point(x, y)),
                "boundary ({x}, {y})"
            );
        }
    }

    #[test]
    fn a_points_bounding_rectangle_contains_just_its_coordinates() {
        let point = Point::<f32>::new_point(-4.0, 2.0);
        let rect = point.bounding_rectangle();
        assert!(rect.contains(&point));
        assert!(!rect.contains(&Point::new_point(-4.0, 3.0)));
        assert!(!Rectangle::EMPTY.contains(&point));
    }
}
