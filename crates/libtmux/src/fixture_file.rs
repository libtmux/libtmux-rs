//! Files a test server creates inside its verified socket directory.

use std::ffi::OsStr;
use std::io::{self, Write as _};
use std::os::fd::OwnedFd;

use rustix::fs::{Mode, OFlags, fchmod, fstat, openat};

/// The config and owner must remain readable even under a restrictive umask.
pub(crate) fn create(directory: &OwnedFd, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
    let mode = Mode::from_raw_mode(0o600);
    let file = openat(
        directory,
        name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
        mode,
    )?;
    fchmod(&file, mode)?;
    if fstat(&file)?.st_mode & 0o777 != 0o600 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    std::fs::File::from(file).write_all(bytes)
}
