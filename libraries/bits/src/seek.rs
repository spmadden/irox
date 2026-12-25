// SPDX-License-Identifier: MIT
// Copyright 2025 IROX Contributors
//
use crate::Error;

/// Enum to indicate how to move a read/write pointer.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

cfg_feature_std! {
    impl From<SeekFrom> for std::io::SeekFrom {
        fn from(fr: SeekFrom) -> Self {
            match fr {
                SeekFrom::Start(n) => std::io::SeekFrom::Start(n),
                SeekFrom::End(n) => std::io::SeekFrom::End(n),
                SeekFrom::Current(n) => std::io::SeekFrom::Current(n),
            }
        }
    }
}

///
/// Trait to move the current read/write position of a stream.  
///
/// There's no reason this trait should have been in std and not core.  
pub trait Seek {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64, Error>;
    fn position(&mut self) -> Result<u64, Error>;

    fn rewind(&mut self) -> Result<(), Error> {
        self.seek(SeekFrom::Start(0))?;
        Ok(())
    }
    fn stream_len(&mut self) -> Result<u64, Error> {
        let old_pos = self.stream_position()?;
        let len = self.seek(SeekFrom::End(0))?;
        if old_pos != len {
            self.seek(SeekFrom::Start(old_pos))?;
        }

        Ok(len)
    }

    fn stream_position(&mut self) -> Result<u64, Error> {
        self.seek(SeekFrom::Current(0))
    }
}

///
/// Trait to permit an atomic Seek+Read operation
pub trait SeekRead {
    /// Seek to the offset, relative to the start of the stream, and read some bytes into the
    /// provided buffer.  The number of bytes read is returned.
    fn seek_read(&mut self, out: &mut [u8], offset: u64) -> Result<usize, Error>;

    /// Fills the buffer starting at `offset`, advancing by the number of bytes read.
    /// A successful zero-byte read immediately retries at the same offset so that an
    /// appendable source can supply data later. If the source keeps returning zero,
    /// the default implementation retries indefinitely.
    ///
    /// For a fixed-length source where zero bytes signify EOF, call
    /// [`Self::seek_read`] and handle `Ok(0)` explicitly.
    fn seek_read_all(&mut self, mut out: &mut [u8], mut offset: u64) -> Result<(), Error> {
        while !out.is_empty() {
            let split = self.seek_read(out, offset)?;
            let (_, newo) = out.split_at_mut(split);
            out = newo;
            offset += split as u64;
        }
        Ok(())
    }
}

///
/// Trait to permit an atomic Seek+Write operation
pub trait SeekWrite {
    /// Seek to the provided offset, relative to the start of the stream, and write some bytes
    /// from the provided buffer.  The number of bytes written is returned.
    fn seek_write(&mut self, input: &[u8], offset: u64) -> Result<usize, Error>;

    /// Writes all the data to the provided offset.  May require multiple file ops & seeks
    /// if the calls do not write all the data.
    fn seek_write_all(&mut self, mut input: &[u8], mut offset: u64) -> Result<(), Error> {
        while !input.is_empty() {
            let split = self.seek_write(input, offset)?;
            let (_, nxt) = input.split_at(split);
            offset += split as u64;
            input = nxt;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, SeekRead};
    use crate::BitsErrorKind;

    #[test]
    fn seek_read_all_retries_a_zero_byte_read_at_the_same_offset() {
        struct GrowingFile {
            calls: usize,
        }

        impl SeekRead for GrowingFile {
            fn seek_read(&mut self, out: &mut [u8], offset: u64) -> Result<usize, Error> {
                self.calls += 1;
                match (self.calls, offset, out) {
                    (1, 7, [first, _]) => {
                        *first = b'a';
                        Ok(1)
                    }
                    (2, 8, [_]) => Ok(0),
                    (3, 8, [second]) => {
                        *second = b'b';
                        Ok(1)
                    }
                    _ => BitsErrorKind::InvalidInput.err("Unexpected read request"),
                }
            }
        }

        let mut source = GrowingFile { calls: 0 };
        let mut output = [0; 2];
        source.seek_read_all(&mut output, 7).unwrap();
        assert_eq!(&output, b"ab");
        assert_eq!(source.calls, 3);
    }
}
