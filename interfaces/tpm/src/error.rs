// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_bits::BitsError;
use irox_tools::StrWrapper;

#[derive(Debug)]
pub enum TpmError {
    BitsError(BitsError),
    IOError(std::io::Error),
    ResponseError(StrWrapper<'static>),
}
macro_rules! impl_error {
    ($typ:path, $val:ident) => {
        impl From<$typ> for TpmError {
            fn from(value: $typ) -> Self {
                Self::$val(value)
            }
        }
    };
}
impl_error!(BitsError, BitsError);
impl_error!(std::io::Error, IOError);
