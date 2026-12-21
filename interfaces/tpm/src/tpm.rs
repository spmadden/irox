// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use crate::clock::TpmsTimeInfo;
use crate::command::{CommandResponseType, Message, StructureType};
use crate::digest::Tpm2BDigest;
use crate::error::TpmError;
use irox_bits::{Bits, BitsWrapper};
use irox_structs::Struct;
use irox_tools::buf::{BufWrapper, FixedU8Buf};
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

pub struct TPM {
    handle: std::fs::File,
}
impl TPM {
    pub fn open<T: AsRef<Path>>(path: T) -> Result<Self, TpmError> {
        let tpm = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self { handle: tpm })
    }
    fn get_response(&mut self) -> Result<Message<'static>, TpmError> {
        let mut buf = FixedU8Buf::<4096>::new();
        let read = self.handle.read(buf.as_mut_full())?;
        buf.update_length(read)?;
        // println!("Read: {read}");
        // buf.as_ref_used().hexdump();
        let mut rd = buf.as_ref_used();

        let message = Message::parse_from(&mut rd)?;
        // println!("{message:?}");
        Ok(message)
    }
    pub fn get_random<const T: usize>(&mut self, out: &mut [u8; T]) -> Result<(), TpmError> {
        let pld = (T as u16).to_be_bytes();
        let cmd = Message {
            tag: StructureType::NoSessions,
            code: CommandResponseType::GetRandom,
            payload: BufWrapper::Borrowed(&pld),
        };

        // let mut wrap = FixedU8Buf::<4096>::default();
        let mut wrap = BitsWrapper::Borrowed(&mut self.handle);
        cmd.write_to(&mut wrap)?;
        // wrap.as_ref_used().hexdump();

        let response = self.get_response()?;
        let mut pld = response.payload.as_ref();
        let mut digst = Tpm2BDigest::parse_from(&mut pld)?;
        if digst.buf.len() != T {
            return Err(TpmError::ResponseError("Length mismatch".into()));
        }
        let mut out = out.as_mut_slice();
        digst.buf.read_all_into(&mut out)?;
        Ok(())
    }

    pub fn read_clock(&mut self) -> Result<TpmsTimeInfo, TpmError> {
        let cmd = Message {
            tag: StructureType::NoSessions,
            code: CommandResponseType::ReadClock,
            payload: BufWrapper::Borrowed(&[]),
        };

        // let mut wrap = FixedU8Buf::<4096>::default();
        let mut wrap = BitsWrapper::Borrowed(&mut self.handle);
        cmd.write_to(&mut wrap)?;
        // wrap.as_ref_used().hexdump();

        let response = self.get_response()?;
        let mut pld = response.payload.as_ref();
        let info = TpmsTimeInfo::parse_from(&mut pld)?;
        Ok(info)
    }
}

// Create a new key under an existing parent.
// let stored = tpm.create(parent, template)?;
//
// // Save it for future use.
// save_object(&stored)?;
//
// // Load it into the TPM.
// let loaded = tpm.load(parent, &stored)?;
//
// // Perform operations using its transient handle.
// tpm.sign(&loaded, digest)?;
//
// // Release the loaded object.
// tpm.flush_context(loaded.handle)?;
