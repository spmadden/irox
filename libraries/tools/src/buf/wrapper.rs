// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//


///
/// Wrapper enum around generic types
#[derive(Clone, Eq, PartialEq, Debug, Hash)]
pub enum BufWrapper<'a> {
    Shared(alloc::sync::Arc < alloc::boxed::Box<[u8]> >),
    Owned(alloc::vec::Vec<u8>),
    Borrowed(&'a [u8])
}
impl BufWrapper<'_> {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn len(&self) -> usize {
        match self {
            BufWrapper::Shared(s) => {
                s.len()
            }
            BufWrapper::Owned(o) => {
                o.len()
            }
            BufWrapper::Borrowed(b) => {
                b.len()
            }
        }
    }
}
impl Default for BufWrapper<'_> {
    fn default() -> Self {
        Self::Owned(Default::default())
    }
}
impl AsRef<[u8]> for BufWrapper<'_> {
    fn as_ref(&self) -> &[u8]{
        match self {
            BufWrapper::Shared(s) => {s.as_ref()},
            BufWrapper::Owned(s) => {s}
            BufWrapper::Borrowed(s) => {s}
        }
    }
}
impl AsMut<[u8]> for BufWrapper<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        match self {
            BufWrapper::Owned(s) => s,
            BufWrapper::Borrowed(s) => {
                *self = BufWrapper::Owned(alloc::vec::Vec::from(*s));
                self.as_mut()
            }
            BufWrapper::Shared(s) => {
                let val = alloc::vec::Vec::from(s.as_ref().as_ref());
                *self = BufWrapper::Owned(val);
                self.as_mut()
            },
        }
    }
}