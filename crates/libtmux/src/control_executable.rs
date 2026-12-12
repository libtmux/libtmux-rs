//! Inspect the same open file that the control client will pin.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt as _;

#[derive(PartialEq, Eq)]
pub(crate) enum Executable {
    Script,
    Elf,
    Other,
}

impl Executable {
    /// Reading the header must leave the file positioned for a full copy.
    pub(crate) fn inspect(file: &File) -> io::Result<Self> {
        let mut magic = [0; 4];
        let count = file.read_at(&mut magic, 0)?;
        Ok(match &magic[..count] {
            [b'#', b'!', ..] => Self::Script,
            b"\x7fELF" => Self::Elf,
            _ => Self::Other,
        })
    }
}
