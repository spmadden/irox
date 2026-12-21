// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_enums::{EnumIterItem, EnumName, EnumTryFromRepr};

#[repr(u16)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, EnumName, EnumTryFromRepr, EnumIterItem)]
pub enum AlgType {
    RSA = 0x0001,
    KeyedHash = 0x0008,
    EllipticCurve = 0x0023,
    SymmetricCipher = 0x0025,
    MLKEM = 0x00A0,
    MLDSA = 0x00A1,
    HASHMLDSA = 0x00A2,
}
impl_u16_constant!(AlgType);

#[repr(u16)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, EnumName, EnumTryFromRepr, EnumIterItem)]
pub enum HashType {
    Sha1 = 0x0004,
    Sha256 = 0x000B,
    Sha384 = 0x000C,
    Sha512 = 0x000D,
    Sm3_256 = 0x0012,
    Sha3_256 = 0x0027,
    Sha3_384 = 0x0028,
    Sha3_512 = 0x0029,
}
impl_u16_constant!(HashType);
