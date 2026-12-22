extern crate alloc;

use crate::alg::HashType;
use alloc::collections::BTreeMap;
use core::fmt::Debug;
use core::fmt::Formatter;

#[derive(Clone)]
pub struct PCRs {
    pub hash: HashType,
    pub pcrs: BTreeMap<u8, Box<[u8]>>,
}
impl PCRs {
    pub fn new(hash: HashType) -> Self {
        Self {
            hash,
            pcrs: BTreeMap::new(),
        }
    }
}
impl Debug for PCRs {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), core::fmt::Error> {
        let mut d = f.debug_struct("PCRs");
        d.field("hash", &self.hash);
        for (k, v) in &self.pcrs {
            d.field(
                &format!("pcr[{k:02}]"),
                &irox_tools::hex::to_hex_str_upper(v),
            );
        }
        d.finish()
    }
}
