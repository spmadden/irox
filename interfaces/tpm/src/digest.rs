// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use crate::alg::HashType;
use core::fmt::Debug;
use irox_bits::{Bits, Error, MutBits};
use irox_structs::Struct;
use irox_tools::vec::VecSizedU16;

#[derive(Clone, Struct, Eq, PartialEq)]
pub struct Tpm2BDigest {
    pub buf: VecSizedU16,
}
impl Debug for Tpm2BDigest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> Result<(), core::fmt::Error> {
        irox_tools::hex::to_hex_fmt(self.buf.as_slice(), f)
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Tpm2PcrSelect {
    pub buf: Vec<u8>,
}
impl Struct for Tpm2PcrSelect {
    type ImplType = Tpm2PcrSelect;

    fn write_to<T: MutBits>(&self, out: &mut T) -> Result<(), Error> {
        out.write_u8(self.buf.len() as u8)?;
        out.write_all_bytes(self.buf.as_slice())?;
        Ok(())
    }

    fn parse_from<T: Bits>(input: &mut T) -> Result<Self::ImplType, Error> {
        let size = input.read_u8()? as usize;
        let buf = input.read_exact_vec(size)?;
        Ok(Self::ImplType { buf })
    }
}

#[derive(Debug, Clone, Struct, Eq, PartialEq)]
pub struct TpmsPcrSelection {
    pub hash: HashType,
    pub pcr: Tpm2PcrSelect,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TpmListPcrSelection {
    pub selection: Vec<TpmsPcrSelection>,
}
impl Struct for TpmListPcrSelection {
    type ImplType = TpmListPcrSelection;

    fn write_to<T: MutBits>(&self, out: &mut T) -> Result<(), Error> {
        out.write_be_u32(self.selection.len() as u32)?;
        for item in &self.selection {
            item.write_to(out)?;
        }
        Ok(())
    }

    fn parse_from<T: Bits>(input: &mut T) -> Result<Self::ImplType, Error> {
        let count = input.read_be_u32()? as usize;
        let mut selection = Vec::with_capacity(count);
        for _ in 0..count {
            selection.push(TpmsPcrSelection::parse_from(input)?);
        }
        Ok(Self::ImplType { selection })
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TpmListDigest {
    pub digests: Vec<Tpm2BDigest>,
}
impl Struct for TpmListDigest {
    type ImplType = TpmListDigest;
    fn write_to<T: MutBits>(&self, out: &mut T) -> Result<(), Error> {
        out.write_be_u32(self.digests.len() as u32)?;
        for item in &self.digests {
            item.write_to(out)?;
        }
        Ok(())
    }
    fn parse_from<T: Bits>(input: &mut T) -> Result<Self::ImplType, Error> {
        let count = input.read_be_u32()? as usize;
        let mut digests = Vec::with_capacity(count);
        for _ in 0..count {
            digests.push(Tpm2BDigest::parse_from(input)?);
        }
        Ok(Self::ImplType { digests })
    }
}
#[derive(Debug, Clone, Struct, Eq, PartialEq)]
pub struct TpmPcrReadResponse {
    pub pcr_update_counter: u32,
    pub pcr_selection: TpmListPcrSelection,
    pub pcr_digests: TpmListDigest,
}
