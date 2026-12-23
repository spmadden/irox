// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#[cfg(test)]
mod tests {
    use irox_units::units::angle::Angle;

    #[test]
    fn degrees_and_radians_cover_all_quadrants() {
        for (degrees, sin, cos) in [
            (0.0_f64, 0.0, 1.0),
            (90.0, 1.0, 0.0),
            (180.0, 0.0, -1.0),
            (270.0, -1.0, 0.0),
            (-450.0, -1.0, 0.0),
        ] {
            for angle in [
                Angle::new_degrees(degrees),
                Angle::new_radians(degrees.to_radians()),
            ] {
                assert!((angle.sin() - sin).abs() < 1e-14, "sin({angle:?})");
                assert!((angle.cos() - cos).abs() < 1e-14, "cos({angle:?})");
            }
        }
    }

    #[test]
    fn repeated_rotations_match_the_fdp_spiral() {
        let step = Angle::new_radians(core::f64::consts::PI / 0.763_932_022_500_210_3);
        // MPFR reference values for the binary64 angle at each index.
        for (index, sin, cos) in [
            (1, -0.8253408053890467, -0.5646348864175501),
            (2, 0.9320324238132275, -0.3623748900804805),
            (3, -0.22717523812546545, 0.9738538962198786),
            (100, 0.3039349803448733, -0.9526927771967002),
            (4_849, -0.971188502638402, -0.23831259375655917),
            (27_872, 0.24361333027257806, -0.9698724376501808),
        ] {
            let angle = step * f64::from(index);
            assert!((angle.sin() - sin).abs() < 1e-14, "sin at index {index}");
            assert!((angle.cos() - cos).abs() < 1e-14, "cos at index {index}");
        }
    }
}
