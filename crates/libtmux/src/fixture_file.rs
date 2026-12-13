//! Files a test server creates inside its verified socket directory.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::Arc;
#[cfg(feature = "control-mode")]
use std::sync::{
    Mutex, MutexGuard, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

use rustix::fs::{AtFlags, Mode, OFlags, fchmod, fstat, openat, unlinkat};
use rustix::io::Errno;

pub(crate) const SOCKET_NAME: &str = "s";
pub(crate) const CONFIG_NAME: &str = "c";
const LOCK_NAME: &str = "s.lock";
/// The sweep checks this PID before reporting an abandoned fixture.
pub(crate) const OWNER_NAME: &str = "owner";

pub(crate) struct Directory {
    parent: OwnedFd,
    fd: OwnedFd,
    name: OsString,
    #[cfg(feature = "control-mode")]
    identity: (u64, u64),
    #[cfg(feature = "control-mode")]
    remove_on_drop: AtomicBool,
}

#[cfg(feature = "control-mode")]
type Directories = std::collections::BTreeMap<(u64, u64), Weak<Directory>>;

#[cfg(feature = "control-mode")]
fn directories() -> MutexGuard<'static, Directories> {
    static DIRECTORIES: Mutex<Directories> = Mutex::new(Directories::new());
    DIRECTORIES.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "control-mode")]
impl Directory {
    // A separate Server can reach this fixture through another socket path.
    pub(crate) fn for_carrier(parent: &Path) -> Option<Arc<Self>> {
        let metadata = fs::metadata(parent).ok()?;
        directories()
            .get(&(metadata.dev(), metadata.ino()))?
            .upgrade()
    }
}

#[cfg(feature = "control-mode")]
impl Drop for Directory {
    fn drop(&mut self) {
        directories().remove(&self.identity);
        if *self.remove_on_drop.get_mut() {
            self.remove_directory();
        }
    }
}

impl Directory {
    pub(crate) fn open(
        parent_path: &Path,
        name: OsString,
        expected: &fs::Metadata,
    ) -> Option<Arc<Self>> {
        let parent = open_directory(parent_path).ok()?;
        let directory = open_owned_directory(&parent, &name).ok()?;
        if !metadata_matches_fd(expected, &directory) {
            return None;
        }
        let verified = open_owned_directory(&parent, &name).ok()?;
        if !same_fd_identity(&directory, &verified) {
            return None;
        }
        let root = Arc::new(Self {
            parent,
            fd: directory,
            name,
            #[cfg(feature = "control-mode")]
            identity: (expected.dev(), expected.ino()),
            #[cfg(feature = "control-mode")]
            remove_on_drop: AtomicBool::new(false),
        });
        #[cfg(feature = "control-mode")]
        directories().insert(root.identity, Arc::downgrade(&root));
        Some(root)
    }

    pub(crate) fn prepare(&self, config: &[u8]) -> io::Result<()> {
        fchmod(&self.fd, Mode::from_raw_mode(0o700))?;
        if fstat(&self.fd)?.st_mode & 0o777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        create(
            &self.fd,
            OsStr::new(OWNER_NAME),
            std::process::id().to_string().as_bytes(),
        )?;
        create(&self.fd, OsStr::new(CONFIG_NAME), config)
    }

    pub(crate) fn cleanup(self: &Arc<Self>) -> bool {
        let socket = self.unlink(SOCKET_NAME);
        let config = self.unlink(CONFIG_NAME);
        let lock = self.unlink(LOCK_NAME);
        if !(socket && config && lock) {
            return false;
        }
        #[cfg(feature = "control-mode")]
        {
            // After unregistration only existing carriers can hold this directory.
            directories().remove(&self.identity);
            if Arc::strong_count(self) > 1 {
                // Keep the owner marker so a concurrent sweep recognises the live fixture.
                self.remove_on_drop.store(true, Ordering::Relaxed);
                return false;
            }
        }
        self.remove_directory()
    }

    fn unlink(&self, name: &str) -> bool {
        matches!(
            unlinkat(&self.fd, name, AtFlags::empty()),
            Ok(()) | Err(Errno::NOENT)
        )
    }

    fn remove_directory(&self) -> bool {
        if !self.unlink(OWNER_NAME) {
            return false;
        }
        let Ok(opened) = open_owned_directory(&self.parent, &self.name) else {
            return false;
        };
        same_fd_identity(&self.fd, &opened)
            && unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR).is_ok()
    }
}

fn open_directory(path: &Path) -> rustix::io::Result<OwnedFd> {
    openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn open_owned_directory(parent: &OwnedFd, name: &OsStr) -> rustix::io::Result<OwnedFd> {
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn metadata_matches_fd(metadata: &fs::Metadata, fd: &OwnedFd) -> bool {
    let Ok(cloned) = fd.try_clone() else {
        return false;
    };
    let Ok(found) = fs::File::from(cloned).metadata() else {
        return false;
    };
    metadata.dev() == found.dev() && metadata.ino() == found.ino()
}

pub(crate) fn same_metadata_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn same_fd_identity(left: &OwnedFd, right: &OwnedFd) -> bool {
    let Ok(left) = fstat(left) else {
        return false;
    };
    let Ok(right) = fstat(right) else {
        return false;
    };
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

/// The config and owner must remain readable even under a restrictive umask.
fn create(directory: &OwnedFd, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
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
    fs::File::from(file).write_all(bytes)
}
