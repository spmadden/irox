// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Full-range floating-point front end for the CORDIC rotation.

use core::f64::consts::{FRAC_PI_2, FRAC_PI_4};

// floor((2/pi) * 2^1152), least significant word first. At f64::MAX the
// discarded tail contributes less than 2^-128 of a quarter turn. Keeping
// this many digits avoids losing the quadrant when reducing a large angle
// against a rounded floating-point value of pi/2.
const TWO_OVER_PI: [u64; 18] = [
    0x6bfb_5fb1_1f8d_5d08,
    0x3d07_39f7_8a52_92ea,
    0x7527_bac7_ebe5_f17b,
    0x4f46_3f66_9e5f_ea2d,
    0x6d36_7ecf_27cb_09b7,
    0xef2f_118b_5a0a_6d1f,
    0x1ff8_97ff_de05_980f,
    0x9c84_5f8b_bdf9_283b,
    0x3991_d639_8353_39f4,
    0xe99c_7026_b45f_7e41,
    0xe882_35f5_2ebb_4484,
    0xfe1d_eb1c_b129_a73e,
    0x0649_2eea_09d1_921c,
    0xb724_6e3a_424d_d2e0,
    0xfe51_63ab_debb_c561,
    0xdb62_9599_3c43_9041,
    0xfc27_57d1_f534_ddc0,
    0xa2f9_836e_4e44_1529,
];

/// Return the nearest quadrant and a remainder in [-pi/4, pi/4].
/// The input is a finite, nonnegative angle in radians.
fn reduce(radians: f64) -> (u8, f64) {
    if radians <= FRAC_PI_4 {
        return (0, radians);
    }

    // x = mantissa * 2^(exponent - 1023 - 52). Compute x * 2/pi modulo
    // four, with two integer bits and 126 fractional bits. Only normalized
    // inputs reach this point. Each product and carry fits in 117 bits.
    let bits = radians.to_bits();
    let mantissa = u128::from((bits & ((1 << 52) - 1)) | (1 << 52));
    let exponent = ((bits >> 52) & 0x7ff) as usize;
    // Even the largest 11-bit exponent leaves a positive shift.
    let shift = (TWO_OVER_PI.len() * 64 + 1023 + 52 - 126) - exponent;
    let mut product = TWO_OVER_PI
        .into_iter()
        .chain([0])
        .scan(0_u128, |carry, word| {
            let value = mantissa * u128::from(word) + *carry;
            *carry = value >> 64;
            Some(value as u64)
        })
        .skip(shift / 64);

    // The 128-bit window may straddle three words. Zero-extend the product.
    let [lo, mid, hi] = core::array::from_fn(|_| u128::from(product.next().unwrap_or_default()));
    let offset = shift % 64;
    let phase = (lo >> offset) | ((mid | (hi << 64)) << (64 - offset));

    // Wrapping is intentional: rounding quadrant 3 up gives quadrant 0.
    // Interpret the fraction as signed *before* converting to f64 so that
    // the distance to a nearby pole survives rounding.
    let quadrant = (phase.wrapping_add(1 << 125) >> 126) as u8;
    let fraction = (phase << 2) as i128;
    const SCALE: f64 = FRAC_PI_2 * f64::from_bits((1023 - 128) << 52);
    (quadrant, fraction as f64 * SCALE)
}

/// Return (cosine, sine), in the same order as the rotation kernel.
pub(super) fn cos_sin(radians: f64) -> (f64, f64) {
    if !radians.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    let (quadrant, r) = reduce(radians.abs());
    let (cos, sin) = if r.abs() <= 1.0 / 32.0 {
        // CORDIC's absolute error dominates tiny residuals near axes. Here
        // the first omitted terms are at most r^8/8! and |r|^9/9!.
        let z = r * r;
        let cos = 1.0 - z * (0.5 - z * (1.0 / 24.0 - z / 720.0));
        let sin = r * (1.0 - z * (1.0 / 6.0 - z * (1.0 / 120.0 - z / 5040.0)));
        (cos, sin)
    } else {
        super::cordic(r)
    };
    let (cos, sin) = match quadrant {
        0 => (cos, sin),
        1 => (-sin, cos),
        2 => (-cos, -sin),
        _ => (sin, -cos),
    };
    (
        cos,
        if radians.is_sign_negative() {
            -sin
        } else {
            sin
        },
    )
}
