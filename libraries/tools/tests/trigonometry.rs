// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Expected values were rounded by GNU MPFR 4.2.2 from the exact binary inputs
//! in radians. Use 53 or 24 bits and round to nearest, ties to even, for each
//! of mpfr_sin, mpfr_cos and mpfr_tan. No host trigonometry is needed here.

#[cfg(test)]
mod tests {
    use core::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, PI, TAU};
    use irox_tools::f64::{cordic, FloatExt};

    // The references include very small values near poles. Compare representable
    // steps at the result's exponent, including the sign, instead of using a
    // fixed absolute tolerance that would accept a zero of the wrong sign.
    fn check_f64(x: f64, sin: f64, cos: f64, tan: f64) {
        for sign in [1.0, -1.0] {
            let x = sign * x;
            for (name, actual, expected, limit) in [
                ("sin", FloatExt::sin(x), sign * sin, 16),
                ("cos", FloatExt::cos(x), cos, 16),
                ("tan", FloatExt::tan(x), sign * tan, 32),
            ] {
                let ulps = actual.to_bits().abs_diff(expected.to_bits());
                assert!(
                    actual.is_sign_negative() == expected.is_sign_negative() && ulps <= limit,
                    "{name}({x:e}) = {actual:e}, expected {expected:e} ({ulps} ULP)"
                );
            }
        }
    }

    #[test]
    fn rotation_returns_cosine_then_sine() {
        for (x, cos, sin) in [
            (0.0, 1.0, 0.0),
            (0.5, 0.8775825618903728, 0.479425538604203),
            (FRAC_PI_4, FRAC_1_SQRT_2, FRAC_1_SQRT_2),
            (FRAC_PI_2, 0.0, 1.0),
        ] {
            for sign in [1.0, -1.0] {
                let (c, s) = cordic(sign * x);
                assert!((c - cos).abs() <= 8.0 * f64::EPSILON, "cos({x})");
                assert!((s - sign * sin).abs() <= 8.0 * f64::EPSILON, "sin({x})");
            }
        }
    }

    #[test]
    fn axes_and_tiny_inputs_preserve_signed_zero() {
        for magnitude in [0.0, f64::from_bits(1), f64::MIN_POSITIVE, 1e-30, 1e-10] {
            for x in [magnitude, -magnitude] {
                assert_eq!(FloatExt::sin(x).to_bits(), x.to_bits(), "sin({x})");
                assert_eq!(FloatExt::tan(x).to_bits(), x.to_bits(), "tan({x})");
                assert_eq!(FloatExt::cos(x).to_bits(), 1.0_f64.to_bits(), "cos({x})");
            }
        }
    }

    #[test]
    fn quadrants_and_multiple_turns() {
        for degrees in -720..=720 {
            let x = f64::from(degrees).to_radians();
            let (sin, cos) = (FloatExt::sin(x), FloatExt::cos(x));
            let y = x + FRAC_PI_2;
            assert!((FloatExt::sin(y) - cos).abs() < 4e-15, "sin({y})");
            assert!((FloatExt::cos(y) + sin).abs() < 4e-15, "cos({y})");
        }
    }

    #[test]
    fn quadrant_boundaries_and_tangent_poles() {
        check_f64(
            (1.0_f64 / 32.0).next_down(),
            0.031244913985326077,
            0.9995117584851364,
            0.031260176501255954,
        );
        check_f64(
            1.0_f64 / 32.0,
            0.03124491398532608,
            0.9995117584851364,
            0.031260176501255954,
        );
        check_f64(
            (1.0_f64 / 32.0).next_up(),
            0.031244913985326087,
            0.9995117584851364,
            0.03126017650125596,
        );
        check_f64(
            FRAC_PI_4.next_down(),
            FRAC_1_SQRT_2.next_down(),
            FRAC_1_SQRT_2,
            0.9999999999999997,
        );
        check_f64(
            FRAC_PI_4,
            FRAC_1_SQRT_2.next_down(),
            FRAC_1_SQRT_2,
            0.9999999999999999,
        );
        check_f64(
            FRAC_PI_4.next_up(),
            FRAC_1_SQRT_2,
            FRAC_1_SQRT_2.next_down(),
            1.0000000000000002,
        );
        check_f64(
            FRAC_PI_2.next_down(),
            1.0,
            2.83276944882399e-16,
            3530114321217157.5,
        );
        check_f64(FRAC_PI_2, 1.0, 6.123233995736766e-17, 1.633123935319537e+16);
        check_f64(
            FRAC_PI_2.next_up(),
            1.0,
            -1.6081226496766366e-16,
            -6218431163823738.0,
        );
        check_f64(PI, 1.2246467991473532e-16, -1.0, -1.2246467991473532e-16);
        check_f64(
            3.0 * FRAC_PI_2,
            -1.0,
            -1.8369701987210297e-16,
            5443746451065123.0,
        );
        check_f64(TAU, -2.4492935982947064e-16, 1.0, -2.4492935982947064e-16);
        check_f64(
            1000.0 * PI,
            -3.2141664592756335e-13,
            1.0,
            -3.2141664592756335e-13,
        );
    }

    #[test]
    fn large_radians_retain_the_quadrant() {
        check_f64(
            1e12,
            -0.6112387023768895,
            0.7914463018528902,
            -0.7723059681318761,
        );
        check_f64(
            1e20,
            -0.6452512852657808,
            0.7639704044417283,
            -0.8446024630198843,
        );
        check_f64(
            1e100,
            -0.3806377310050287,
            0.9247242387519338,
            -0.4116229628832498,
        );
        check_f64(
            1e300,
            -0.8178819121159085,
            -0.5753861119575491,
            1.4214488238747245,
        );
        check_f64(
            f64::MAX,
            0.004961954789184062,
            -0.9999876894265599,
            -0.004962015874444895,
        );
        // Peak sine, cosine and tangent ULP differences found by replaying
        // trigonometry_sweep against MPFR.
        check_f64(
            -5.691_447_016_143_728e274,
            0.08895114922279343,
            -0.9960359898376887,
            -0.08930515576780379,
        );
        check_f64(
            -3.939_321_078_516_103e220,
            0.9852481108057247,
            0.17113199628868483,
            5.757240797587008,
        );
        check_f64(
            -5.526_807_977_761_028e204,
            -0.6895643719423287,
            0.7242243968189568,
            -0.9521418706289558,
        );
        // Exercise every position of the reduction window.
        for exponent in 1022..=2046_u64 {
            let x = f64::from_bits((exponent << 52) | 0x000a_bcde_f012_3456);
            let (s, c) = (FloatExt::sin(x), FloatExt::cos(x));
            assert!(
                (s * s + c * c - 1.0).abs() <= 16.0 * f64::EPSILON,
                "x={x:e}"
            );
        }
    }

    #[test]
    fn non_finite_inputs_produce_nan() {
        for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(FloatExt::sin(x).is_nan(), "sin({x})");
            assert!(FloatExt::cos(x).is_nan(), "cos({x})");
            assert!(FloatExt::tan(x).is_nan(), "tan({x})");
        }
    }

    #[test]
    fn single_precision_matches_mpfr() {
        for x in [0.0, -0.0, f32::from_bits(1), -f32::MIN_POSITIVE] {
            assert_eq!(FloatExt::sin(x).to_bits(), x.to_bits(), "sin({x})");
            assert_eq!(FloatExt::cos(x).to_bits(), 1.0_f32.to_bits(), "cos({x})");
            assert_eq!(FloatExt::tan(x).to_bits(), x.to_bits(), "tan({x})");
        }
        // Binary32 input, sine, cosine, tangent. The three consecutive
        // inputs straddling pi/2 exercise both sides of the pole.
        for (bits, sin, cos, tan) in [
            (0x3f00_0000, 0x3ef5_7744, 0x3f60_a940, 0x3f0b_da7b),
            (0x3fc9_0fda, 0x3f80_0000, 0x33a2_2169, 0x4b4a_1bda),
            (0x3fc9_0fdb, 0x3f80_0000, 0xb33b_bd2e, 0xcbae_8a4a),
            (0x3fc9_0fdc, 0x3f80_0000, 0xb42e_ef4c, 0xcabb_50c8),
            (0x4049_0fdb, 0xb3bb_bd2e, 0xbf80_0000, 0x33bb_bd2e),
            (0x5863_5fa9, 0x3f7e_933f, 0x3dd7_c630, 0x4117_046b),
            (0xc4c8_5eed, 0xbf2f_47cc, 0x3f3a_94ef, 0xbf70_7e77),
            (0x7f7f_ffff, 0xbf05_99b3, 0x3f5a_5f96, 0xbf1c_9eca),
        ] {
            let x = f32::from_bits(bits);
            // The std backend may differ by a representable step from MPFR.
            let limit = u32::from(cfg!(feature = "std"));
            for (name, value, expected) in [
                ("sin", FloatExt::sin(x), sin),
                ("cos", FloatExt::cos(x), cos),
                ("tan", FloatExt::tan(x), tan),
            ] {
                let ulps = value.to_bits().abs_diff(expected);
                assert!(ulps <= limit, "{name}({x:e}) = {value:e} ({ulps} ULP)");
            }
        }
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(FloatExt::sin(x).is_nan());
            assert!(FloatExt::cos(x).is_nan());
            assert!(FloatExt::tan(x).is_nan());
        }
    }
}
