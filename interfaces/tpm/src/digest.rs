// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use crate::alg::AlgType;
use irox_structs::Struct;
use irox_tools::vec::{VecSizedU16, VecSizedU8};

#[derive(Debug, Clone, Struct, Eq, PartialEq)]
pub struct Tpm2BDigest {
    pub buf: VecSizedU16,
}

#[derive(Debug, Clone, Struct, Eq, PartialEq)]
pub struct Tpm2PcrSelect {
    pub buf: VecSizedU8,
}

#[derive(Debug, Clone, Struct, Eq, PartialEq)]
pub struct TpmsPcrSelection {
    pub hash: AlgType,
    pub pcr: Tpm2PcrSelect,
}
