// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

pub struct StoredObject {
    public: Vec<u8>,  // TPM2B_PUBLIC
    private: Vec<u8>, // TPM2B_PRIVATE
}

pub struct LoadedObject {
    handle: u32,
    name: Vec<u8>, // TPM2B_NAME
}
