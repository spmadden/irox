// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Compare the trait implementation, including no_std builds, with the host's
//! intrinsic operations. Compare bits so that negative zero is observable.

#[cfg(test)]
mod tests {
    use irox_tools::f64::FloatExt;

    macro_rules! check_rounding {
        ($float:ty) => {{
            let integral = 1.0 / <$float>::EPSILON;
            for magnitude in [
                0.0,
                <$float>::from_bits(1),
                <$float>::MIN_POSITIVE,
                0.2,
                0.5,
                (0.5 as $float).next_down(),
                1.0,
                1.5,
                2.5,
                integral - 0.5,
                integral,
                1e30,
                <$float>::MAX,
                <$float>::INFINITY,
            ] {
                for x in [magnitude, -magnitude] {
                    assert_eq!(
                        FloatExt::trunc(x).to_bits(),
                        x.trunc().to_bits(),
                        "trunc({x})"
                    );
                    assert_eq!(
                        FloatExt::floor(x).to_bits(),
                        x.floor().to_bits(),
                        "floor({x})"
                    );
                    assert_eq!(FloatExt::ceil(x).to_bits(), x.ceil().to_bits(), "ceil({x})");
                    assert_eq!(
                        FloatExt::round(x).to_bits(),
                        x.round().to_bits(),
                        "round({x})"
                    );
                }
            }
            assert!(FloatExt::trunc(<$float>::NAN).is_nan());
            assert!(FloatExt::floor(<$float>::NAN).is_nan());
            assert!(FloatExt::ceil(<$float>::NAN).is_nan());
            assert!(FloatExt::round(<$float>::NAN).is_nan());
        }};
    }

    #[test]
    fn rounding_f32() {
        check_rounding!(f32);
    }

    #[test]
    fn rounding_f64() {
        check_rounding!(f64);
    }
}
