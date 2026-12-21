// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

pub enum Authorization {
    Password(Vec<u8>),
    Hmac(SessionHandle),
    Policy(SessionHandle),
}

pub struct Session {
    handle: u32,
    kind: SessionKind,
    auth_hash: HashAlgorithm,

    nonce_caller: Vec<u8>,
    nonce_tpm: Vec<u8>,
    session_key: Vec<u8>,

    symmetric: SymmetricDefinition,
    attributes: u8,
}