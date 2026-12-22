// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use crate::alg::HashType;
use crate::clock::TpmsTimeInfo;
use crate::command::{CommandResponseType, Message, StructureType};
use crate::digest::{
    Tpm2BDigest, Tpm2PcrSelect, TpmListPcrSelection, TpmPcrReadResponse, TpmsPcrSelection,
};
use crate::error::TpmError;
use crate::pcr::PCRs;
use irox_bits::{Bits, BitsWrapper, WriteToBEBits};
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
        // irox_tools::hex::HexDump::hexdump(&mut buf.as_ref_used());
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

    pub fn read_pcrs(&mut self, hash_type: HashType) -> Result<PCRs, TpmError> {
        let mut out = PCRs::new(hash_type);
        let mut idx = 0;
        for mask in &[0xFF0000, 0x00FF00, 0x0000FF] {
            let mut buf = Vec::<u8>::new();
            mask.write_be_to(&mut buf)?;
            buf.reverse();
            buf.pop();
            buf.reverse();
            let msg = TpmListPcrSelection {
                selection: Vec::from([TpmsPcrSelection {
                    hash: hash_type,
                    pcr: Tpm2PcrSelect { buf },
                }]),
            };
            let mut buf = Vec::<u8>::new();
            msg.write_to(&mut buf)?;
            let cmd = Message {
                tag: StructureType::NoSessions,
                code: CommandResponseType::PcrRead,
                payload: BufWrapper::Borrowed(buf.as_slice()),
            };

            let mut wrap = BitsWrapper::Borrowed(&mut self.handle);
            cmd.write_to(&mut wrap)?;
            let response = self.get_response()?;
            if response.code != CommandResponseType::NoError {
                return Err(TpmError::ResponseError("PCR read error".into()));
            }
            let mut pld = response.payload.as_ref();
            let mut selection = TpmPcrReadResponse::parse_from(&mut pld)?;
            for digest in selection.pcr_digests.digests.drain(..) {
                let b = digest.buf;
                out.pcrs.insert(idx, b.take().into_boxed_slice());
                idx += 1;
            }
        }
        Ok(out)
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
