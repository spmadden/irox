// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Inverse tangent in radians. Reference values are GNU MPFR 4.2.2, nearest
//! with ties to even, from the exact binary inputs at 53 or 24 bits.

#[cfg(test)]
mod tests {
    use irox_tools::f64::FloatExt;

    macro_rules! special_cases {
        ($float:ident) => {{
            use core::$float::consts::{FRAC_PI_2, FRAC_PI_4, PI};
            let inf = $float::INFINITY;
            for sign in [1.0 as $float, -1.0] {
                let zero = sign * 0.0;
                assert_eq!(FloatExt::atan(zero).to_bits(), zero.to_bits());
                assert_eq!(
                    FloatExt::atan(sign * inf).to_bits(),
                    (sign * FRAC_PI_2).to_bits()
                );
                for (y, x, angle) in [
                    (0.0, 0.0, 0.0),
                    (0.0, -0.0, PI),
                    (0.0, 1.0, 0.0),
                    (0.0, -1.0, PI),
                    (1.0, 0.0, FRAC_PI_2),
                    (1.0, -0.0, FRAC_PI_2),
                    (1.0, inf, 0.0),
                    (1.0, -inf, PI),
                    (inf, 1.0, FRAC_PI_2),
                    (inf, -1.0, FRAC_PI_2),
                    (inf, inf, FRAC_PI_4),
                    (inf, -inf, 3.0 * FRAC_PI_4),
                ] {
                    let actual = FloatExt::atan2(sign * y, x);
                    assert_eq!(
                        actual.to_bits(),
                        (sign * angle).to_bits(),
                        "atan2({}, {x})",
                        sign * y
                    );
                }
            }
            let nan = $float::NAN;
            assert!(FloatExt::atan(nan).is_nan());
            assert!(FloatExt::atan2(nan, 0.0).is_nan());
            assert!(FloatExt::atan2(inf, nan).is_nan());
        }};
    }

    #[test]
    fn signed_axes_and_nonfinite_f64() {
        special_cases!(f64);
    }

    #[test]
    fn signed_axes_and_nonfinite_f32() {
        special_cases!(f32);
    }

    #[test]
    fn atan_preserves_small_values_and_spans_the_diagonal() {
        for (x, expected) in [
            (f64::from_bits(1), f64::from_bits(1)),
            (f64::MIN_POSITIVE, f64::MIN_POSITIVE),
            (0.03125, 0.031239833430268277),
            (0.218994140625, 0.2155906794315661),
            (0.75, 0.6435011087932844),
            (1.0_f64.next_down(), core::f64::consts::FRAC_PI_4),
            (1.0_f64.next_up(), core::f64::consts::FRAC_PI_4.next_up()),
            (1.5, 0.982793723247329),
            (f64::MAX, core::f64::consts::FRAC_PI_2),
        ] {
            for sign in [-1.0, 1.0] {
                let actual = FloatExt::atan(sign * x);
                let expected = sign * expected;
                assert!(
                    (actual - expected).abs() <= 4.0 * f64::EPSILON * expected.abs(),
                    "atan({x}) = {actual}"
                );
            }
        }
    }

    #[test]
    fn atan2_preserves_quadrants_and_scale() {
        let tiny = f64::from_bits(1);
        for (y, x, expected) in [
            (3.0, 7.0, 0.40489178628508343_f64),
            (
                -1.9180542738956676e-197,
                1.884531835525305e-197,
                -0.7942136297750723,
            ),
            (1.0, -2.0, 2.677945044588987),
            (-2.0, -1.0, -2.0344439357957027),
            (-2.0, 1.0, -1.1071487177940904),
            (tiny, 3.0 * tiny, 0.3217505543966422),
            (3.0 * tiny, 2.0 * tiny, 0.982793723247329),
            (f64::MAX, f64::MAX / 2.0, 1.1071487177940904),
            (f64::MAX, tiny, core::f64::consts::FRAC_PI_2),
        ] {
            let actual = FloatExt::atan2(y, x);
            assert!(
                actual.to_bits().abs_diff(expected.to_bits()) <= 8,
                "atan2({y}, {x}) = {actual}"
            );
        }
        assert_eq!(
            FloatExt::atan2(-tiny, f64::MAX).to_bits(),
            (-0.0_f64).to_bits()
        );
    }

    #[test]
    fn single_precision_matches_mpfr() {
        let tiny = f32::from_bits(1);
        assert_eq!(FloatExt::atan(tiny).to_bits(), tiny.to_bits());
        for (y, x, atan, atan2) in [
            (3.0_f32, 7.0, 0x3f9f_e0bb, 0x3ecf_4dfa),
            (-2.0, -1.0, 0xbf8d_b70d, 0xc002_3454),
            (tiny, 3.0 * tiny, 1, 0x3ea4_bc7d),
            (f32::MAX, f32::MAX / 2.0, 0x3fc9_0fdb, 0x3f8d_b70d),
        ] {
            assert!(FloatExt::atan(y).to_bits().abs_diff(atan) <= 1, "atan({y})");
            assert!(
                FloatExt::atan2(y, x).to_bits().abs_diff(atan2) <= 1,
                "atan2({y}, {x})"
            );
        }
    }
}
