//! The paste-buffer stdin budget shared by the native clients.

use std::io;

use crate::Error;

/// One input chunk, an explicit EOF, or a reason to abort with stdin open.
pub type Chunk = Result<Option<Vec<u8>>, Error>;

/// The total byte limit and per-read allowance for one native upload.
#[derive(Debug)]
pub struct Budget {
    limit: usize,
    remaining: usize,
}

impl Budget {
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self {
            limit,
            remaining: limit,
        }
    }

    #[must_use]
    pub fn scratch(&self) -> Vec<u8> {
        // Read one extra byte to distinguish an exact fit from excess input.
        vec![0; self.remaining.saturating_add(1).min(16 * 1024)]
    }

    pub fn chunk(&mut self, mut scratch: Vec<u8>, read: io::Result<usize>) -> Chunk {
        let count = read.map_err(|error| Error::BufferInputRead { kind: error.kind() })?;
        if count == 0 {
            return Ok(None);
        }
        if count > scratch.len() {
            return Err(Error::BufferInputRead {
                kind: io::ErrorKind::InvalidData,
            });
        }
        self.remaining = self
            .remaining
            .checked_sub(count)
            .ok_or(Error::BufferInputLimit { limit: self.limit })?;
        scratch.truncate(count);
        Ok(Some(scratch))
    }
}
