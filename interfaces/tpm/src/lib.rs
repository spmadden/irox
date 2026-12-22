// SPDX-License-Identifier: MIT
// Copyright 2025 IROX Contributors
//

//!
//! Native Rust TPM2 Interface
//!

#![forbid(unsafe_code)]
#![warn(clippy::alloc_instead_of_core)]
#![warn(clippy::std_instead_of_alloc)]
#![warn(clippy::std_instead_of_core)]
#![cfg_attr(docsrs, feature(doc_cfg))]

// mod session;

macro_rules! impl_u16_constant {
    ($strukt:ident) => {
        impl irox_structs::Struct for $strukt {
            type ImplType = $strukt;

            fn write_to<T: irox_bits::MutBits>(&self, out: &mut T) -> Result<(), irox_bits::Error> {
                out.write_be_u16(*self as u16)
            }

            fn parse_from<T: irox_bits::Bits>(
                input: &mut T,
            ) -> Result<Self::ImplType, irox_bits::Error> {
                <Self::ImplType>::try_from(input.read_be_u16()?).map_err(|_| {
                    irox_bits::Error::new(
                        irox_bits::BitsErrorKind::InvalidInput,
                        "Invalid constant",
                    )
                })
            }
        }
    };
}

extern crate core;

pub mod alg;
pub mod clock;
pub mod command;
pub mod digest;
mod error;
// mod objects;
// pub use objects::*;
pub mod pcr;
mod tpm;

pub use error::*;
pub use tpm::*;
