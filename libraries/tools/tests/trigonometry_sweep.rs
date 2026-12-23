// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Run with `cargo test -p irox-tools --release --no-default-features --test
//! trigonometry_sweep -- --ignored --nocapture`.
//!
//! Compare the local implementation with the host for diagnostic purposes.
//! The pass criteria are independent of the host's trigonometry. See
//! `trigonometry.rs` for the separately rounded MPFR reference cases.

#![cfg(not(feature = "std"))]

#[cfg(test)]
mod tests {
    use core::f64::consts::FRAC_PI_2;
    use irox_tools::f64::FloatExt;

    #[derive(Default)]
    struct Maximum {
        difference: f64,
        radians: f64,
    }

    impl Maximum {
        fn observe(&mut self, radians: f64, difference: f64) {
            if difference > self.difference {
                self.difference = difference;
                self.radians = radians;
            }
        }
    }

    #[derive(Default)]
    struct Sweep {
        finite: usize,
        sin: Maximum,
        cos: Maximum,
        tan_relative: Maximum,
        norm: Maximum,
    }

    impl Sweep {
        fn observe(&mut self, x: f64, [sin, cos, tan]: [f64; 3], host: [f64; 3], eps: f64) {
            if !x.is_finite() {
                assert!(sin.is_nan() && cos.is_nan() && tan.is_nan(), "x={x:e}");
                return;
            }
            self.finite += 1;
            assert!(
                sin.is_finite() && cos.is_finite() && tan.is_finite(),
                "x={x:e}"
            );
            let norm = (sin * sin + cos * cos - 1.0).abs();
            assert!(norm <= 16.0 * eps, "x={x:e}, unit circle error={norm:e}");
            assert!((tan * cos - sin).abs() <= 2.0 * eps, "x={x:e}, tan={tan:e}");
            self.norm.observe(x, norm);

            let [host_sin, host_cos, host_tan] = host;
            self.sin.observe(x, (sin - host_sin).abs());
            self.cos.observe(x, (cos - host_cos).abs());
            if host_tan != 0.0 {
                self.tan_relative
                    .observe(x, ((tan - host_tan) / host_tan).abs());
            }
        }

        fn sample_f64(&mut self, x: f64) {
            self.observe(
                x,
                [FloatExt::sin(x), FloatExt::cos(x), FloatExt::tan(x)],
                [x.sin(), x.cos(), x.tan()],
                f64::EPSILON,
            );
        }

        fn sample_f32(&mut self, x: f32) {
            self.observe(
                f64::from(x),
                [FloatExt::sin(x), FloatExt::cos(x), FloatExt::tan(x)].map(f64::from),
                [x.sin(), x.cos(), x.tan()].map(f64::from),
                f64::from(f32::EPSILON),
            );
        }

        fn report(&self, precision: &str) {
            println!("{precision}, {} finite samples", self.finite);
            for (label, peak) in [
                ("absolute sine difference from host", &self.sin),
                ("absolute cosine difference from host", &self.cos),
                ("relative tangent difference from host", &self.tan_relative),
                ("unit circle error", &self.norm),
            ] {
                println!(
                    "  max {label} = {:e} at {:e} rad",
                    peak.difference, peak.radians
                );
            }
        }
    }

    #[test]
    #[ignore = "four million samples, run in release mode"]
    fn accuracy_sweep() {
        let mut double = Sweep::default();
        let mut single = Sweep::default();
        // Retain the original xorshift64 sequence for reproducible comparisons.
        let mut state = 0x87f5_824b_6210_cd51_u64;
        for _ in 0..1_000_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            double.sample_f64(f64::from_bits(state));
            single.sample_f32(f32::from_bits(state as u32));
        }
        for k in -100_000..=100_000 {
            let x = f64::from(k) * FRAC_PI_2;
            for near in [
                x.next_down(),
                x,
                x.next_up(),
                x + 0.03125,
                x - 0.03125,
                x + 0.4,
                x - 0.4,
            ] {
                double.sample_f64(near);
            }
            let x = x as f32;
            for near in [x.next_down(), x, x.next_up()] {
                single.sample_f32(near);
            }
        }
        double.report("f64");
        single.report("f32");
    }
}
