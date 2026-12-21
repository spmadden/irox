// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_structs::Struct;

#[derive(Default, Debug, Copy, Clone, Struct, Eq, PartialEq)]
pub struct TpmsClockInfo {
    /// Time value in ms that advances while the TPM is powered
    pub clock: u64,
    /// The number of occurrences of TPM Reset since the last TPM2_Clear
    pub reset_count: u32,
    /// The number of times that TPM2_Shutdown or TPM_Hash_Start since the last
    /// TPM2_Clear
    pub restart_count: u32,
    /// No value of Clock greater than the current value of Clock has been
    /// previously reported by the TPM.  (Clock hasn't jumped back)
    pub safe: u8,
}
#[derive(Default, Debug, Copy, Clone, Struct, Eq, PartialEq)]
pub struct TpmsTimeInfo {
    /// Time in milliseconds since the Time circuit was last reset
    pub time: u64,
    /// Clock info
    pub clockinfo: TpmsClockInfo,
}
