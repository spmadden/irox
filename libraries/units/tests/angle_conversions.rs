// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#[cfg(test)]
mod tests {
    use core::f64::consts::{FRAC_PI_2, TAU};
    use irox_units::units::angle::{Angle, AngleUnits};
    use irox_units::units::{FromUnits, Unit};

    const TURN: [(AngleUnits, f64); 6] = [
        (AngleUnits::Radians, TAU),
        (AngleUnits::Degrees, 360.0),
        (AngleUnits::Minutes, 21_600.0),
        (AngleUnits::Seconds, 1_296_000.0),
        (AngleUnits::Revolutions, 1.0),
        (AngleUnits::Mils, 6_400.0),
    ];

    #[test]
    fn quarter_turn_in_every_unit() {
        for (unit, turn) in TURN {
            let angle = Angle::new(turn / 4.0, unit);
            let radians = angle.as_radians().value();
            assert!(
                (radians - FRAC_PI_2).abs() <= f64::EPSILON,
                "{angle:?} gave {radians} radians"
            );
            assert!(
                (angle.as_degrees().value() - 90.0).abs() < 1e-13,
                "{angle:?}"
            );
        }
    }

    #[test]
    fn conversions_preserve_signed_turns() {
        for (source, from) in TURN {
            for (target, to) in TURN {
                for turns in [1.0, -0.25, -2.125, 3.5] {
                    let angle = Angle::new(turns * from, source);
                    let converted = angle.as_unit(target);
                    let expected = turns * to;
                    assert_eq!(converted.units(), target);
                    assert!(
                        converted.value().to_bits().abs_diff(expected.to_bits()) <= 2,
                        "{angle:?} gave {converted:?}, expected {expected}"
                    );
                    let restored = converted.as_unit(source);
                    assert!(
                        restored.value().to_bits().abs_diff(angle.value().to_bits()) <= 3,
                        "{angle:?} via {target:?} gave {restored:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn single_precision_conversions_preserve_signed_turns() {
        for (source, from) in TURN {
            for (target, to) in TURN {
                for turns in [1.0, -0.25, -2.125, 3.5] {
                    let value = (turns * from) as f32;
                    let expected = (turns * to) as f32;
                    let converted = target.from(value, source);
                    assert!(
                        converted.to_bits().abs_diff(expected.to_bits()) <= 2,
                        "{value} {source:?} to {target:?} gave {converted}, expected {expected}"
                    );
                    let restored = source.from(converted, target);
                    assert!(
                        restored.to_bits().abs_diff(value.to_bits()) <= 3,
                        "{value} {source:?} via {target:?} gave {restored}"
                    );
                }
            }
        }
    }

    #[test]
    fn conversion_does_not_lose_representable_extremes() {
        let minutes = AngleUnits::Minutes;
        let seconds = AngleUnits::Seconds;
        // Applying either factor to the input before forming their ratio can
        // overflow the large input or round the smallest subnormal to zero.
        let large = minutes.from(f64::MAX, seconds);
        assert!(large.is_finite() && large.to_bits().abs_diff((f64::MAX / 60.0).to_bits()) <= 1);
        let large = minutes.from(f32::MAX, seconds);
        assert!(large.is_finite() && large.to_bits().abs_diff((f32::MAX / 60.0).to_bits()) <= 1);
        assert_eq!(seconds.from(f64::from_bits(1), minutes).to_bits(), 60);
        assert_eq!(seconds.from(f32::from_bits(1), minutes).to_bits(), 60);
        for (unit, _) in TURN {
            assert_eq!(unit.from(-0.0_f64, seconds).to_bits(), (-0.0_f64).to_bits());
            assert_eq!(unit.from(f64::MAX, unit).to_bits(), f64::MAX.to_bits());
        }
    }
}
