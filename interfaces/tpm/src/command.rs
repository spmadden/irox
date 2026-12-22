// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_bits::{Bits, BitsErrorKind, Error, MutBits};
use irox_enums::{EnumIterItem, EnumName, EnumTryFromRepr};
use irox_structs::Struct;
use irox_tools::buf::{BufWrapper, FixedU8Buf};

#[derive(Debug, Clone)]
pub struct Message<'a> {
    pub tag: StructureType,
    // pub code: u32,
    pub code: CommandResponseType,
    pub payload: BufWrapper<'a>,
}

impl Struct for Message<'_> {
    type ImplType = Message<'static>;

    fn write_to<T: MutBits>(&self, out: &mut T) -> Result<(), Error> {
        let size = 4 + 2 + 4 + self.payload.len();
        let mut buf = FixedU8Buf::<4096>::default();
        self.tag.write_to(&mut buf)?;
        buf.write_be_u32(size as u32)?;
        // buf.write_be_u32(self.code)?;
        self.code.write_to(&mut buf)?;
        buf.write_all_bytes(self.payload.as_ref())?;
        out.write_all_bytes(buf.as_ref_used())?;
        Ok(())
    }

    fn parse_from<T: Bits>(input: &mut T) -> Result<Self::ImplType, Error> {
        let tag = StructureType::parse_from(input)?;
        let size = input.read_be_u32()?;
        let code = CommandResponseType::parse_from(input)?;
        // println!("{size} // {code:?}");
        // let code = input.read_be_u32()?;
        let rem = size.saturating_sub(2).saturating_sub(4).saturating_sub(4);
        let payload = input.read_exact_vec(rem as usize)?;

        Ok(Self::ImplType {
            tag,
            code,
            payload: BufWrapper::Owned(payload),
        })
    }
}

#[repr(u16)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, EnumName, EnumTryFromRepr, EnumIterItem)]
pub enum StructureType {
    RspCommand = 0x00C4,
    Null = 0x8000,
    NoSessions = 0x8001,
    Sessions = 0x8002,
    // skip a few
    Verified = 0x8022,
    MessageVerified = 0x8025,
    DigestVerified = 0x8029,
}
impl_u16_constant!(StructureType);

#[repr(u32)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, EnumName, EnumTryFromRepr, EnumIterItem)]
pub enum CommandResponseType {
    NoError = 0x0000,
    GetRandom = 0x017B,
    ReadClock = 0x0181,
    PcrRead = 0x017E,

    ErrParamWrongSize = 0x01D5,
}
impl Struct for CommandResponseType {
    type ImplType = CommandResponseType;

    fn write_to<T: MutBits>(&self, out: &mut T) -> Result<(), Error> {
        out.write_be_u32(*self as u32)
    }

    fn parse_from<T: Bits>(input: &mut T) -> Result<Self::ImplType, Error> {
        <Self::ImplType>::try_from(input.read_be_u32()?)
            .map_err(|()| Error::new(BitsErrorKind::InvalidInput, "Invalid constant"))
    }
}
