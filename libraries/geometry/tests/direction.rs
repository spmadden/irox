// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#[cfg(test)]
mod tests {
    use irox_geometry::{LineSegment, Point, Point2D, Vector, Vector2D};

    #[test]
    fn directions_are_measured_counterclockwise_from_positive_x() {
        let vector = Vector::new(-1.0_f64, 1.0);
        let axis = Vector::new(0.0_f64, 1.0);
        assert!((vector.direction().as_degrees().value() - 135.0).abs() < 1e-12);
        assert!((vector.angle(&axis).as_degrees().value() - 45.0).abs() < 1e-12);
    }

    #[test]
    fn line_angle_uses_the_displacement() {
        let line = LineSegment {
            start: Point::new_point(3.0_f32, 5.0),
            end: Point::new_point(2.0, 4.0),
        };
        assert!((line.angle().as_degrees().value() + 135.0).abs() < 1e-5);
    }
}
