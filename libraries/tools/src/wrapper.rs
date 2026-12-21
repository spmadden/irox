// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

///
/// Wrapper enum around generic types
#[derive(Clone, Eq, PartialEq, Debug, Hash)]
pub enum Wrapper<'a, T> {
    #[cfg(any(all(doc, docsrs), feature = "alloc"))]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    Shared(alloc::sync::Arc<T>),
    Owned(T),
    Borrowed(&'a T),
}
impl<T> Default for Wrapper<'_, T>
where
    T: Default,
{
    fn default() -> Self {
        Self::Owned(T::default())
    }
}
impl<T> AsRef<T> for Wrapper<'_, T> {
    fn as_ref(&self) -> &T {
        match self {
            #[cfg(any(all(doc, docsrs), feature = "alloc"))]
            Wrapper::Shared(s) => s.as_ref(),
            Wrapper::Owned(s) => s,
            Wrapper::Borrowed(s) => s,
        }
    }
}
impl<T> AsMut<T> for Wrapper<'_, T>
where
    T: Clone,
{
    fn as_mut(&mut self) -> &mut T {
        match self {
            Wrapper::Owned(s) => s,
            Wrapper::Borrowed(s) => {
                *self = Wrapper::Owned(s.clone());
                self.as_mut()
            }
            #[cfg(any(all(doc, docsrs), feature = "alloc"))]
            Wrapper::Shared(s) => {
                let val = s.as_ref().clone();
                *self = Wrapper::Owned(val);
                self.as_mut()
            }
        }
    }
}
