//! Descriptor-relative cleanup of private tmux socket directories.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "control-mode")]
use std::sync::{
    Mutex, MutexGuard, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, fchmod, fstat, mkdirat, openat, statat, unlinkat,
};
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
    has_config: bool,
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

pub(crate) struct SocketFiles {
    directory: Arc<Directory>,
    socket: Socket,
}

enum Socket {
    Fixture,
    Unclaimed,
    Starting(fs::File),
    Listening(rustix::fs::Stat),
}

impl SocketFiles {
    pub(crate) fn create_in(
        root: &Path,
        has_config: bool,
        hook: impl FnOnce(&Path),
    ) -> io::Result<(PathBuf, Self)> {
        let root = root.canonicalize()?;
        let random = getrandom::u64().map_err(|_| io::Error::other("no random directory name"))?;
        let name = OsString::from(format!("s-{random:016x}"));
        let path = root.join(&name);
        let parent = open_directory(&root)?;
        mkdirat(&parent, &name, Mode::from_raw_mode(0o700))?;
        let initial = fs::symlink_metadata(&path)?;
        if !initial.is_dir() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fd = match open_verified(&parent, &name, &path, &initial, hook) {
            Ok(fd) => fd,
            Err(error) => {
                // Opening the new directory can exhaust the descriptor table.
                // A metadata check and rmdir need no further descriptor.
                if fs::symlink_metadata(&path).is_ok_and(|entry| same_file(&initial, &entry)) {
                    unlinkat(&parent, &name, AtFlags::REMOVEDIR)?;
                }
                return Err(error);
            }
        };
        let directory = Arc::new(Directory {
            parent,
            fd,
            name,
            has_config,
            #[cfg(feature = "control-mode")]
            identity: (initial.dev(), initial.ino()),
            #[cfg(feature = "control-mode")]
            remove_on_drop: AtomicBool::new(false),
        });
        #[cfg(feature = "control-mode")]
        directories().insert(directory.identity, Arc::downgrade(&directory));
        let socket = if has_config {
            Socket::Fixture
        } else {
            Socket::Unclaimed
        };
        Ok((path, Self { directory, socket }))
    }

    pub(crate) fn prepare(&mut self, config: Option<&[u8]>) -> io::Result<()> {
        let fd = &self.directory.fd;
        fchmod(fd, Mode::from_raw_mode(0o700))?;
        if fstat(fd)?.st_mode & 0o777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Some(config) = config {
            create(
                fd,
                OsStr::new(OWNER_NAME),
                std::process::id().to_string().as_bytes(),
            )?;
            create(fd, OsStr::new(CONFIG_NAME), config)?;
        } else {
            // tmux opens this file before startup and unlinks it after binding.
            // Keep its identity until readiness so cancellation can remove it.
            self.socket = Socket::Starting(create(fd, OsStr::new(LOCK_NAME), &[])?);
        }
        Ok(())
    }

    pub(crate) fn remember_socket(&mut self) -> bool {
        if matches!(self.socket, Socket::Fixture) {
            // A fixture wrapper can use a plain file as a socket stand-in.
            return true;
        }
        let Ok(stat) = statat(&self.directory.fd, SOCKET_NAME, AtFlags::SYMLINK_NOFOLLOW) else {
            return false;
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::Socket {
            return false;
        }
        self.socket = Socket::Listening(stat);
        true
    }

    pub(crate) fn disown_socket(&mut self) {
        if !matches!(self.socket, Socket::Fixture) {
            self.socket = Socket::Unclaimed;
        }
    }

    pub(crate) fn cleanup(&self) -> bool {
        let directory = &self.directory;
        let cleaned = match &self.socket {
            Socket::Fixture => {
                let socket = directory.unlink(SOCKET_NAME);
                let config = directory.unlink(CONFIG_NAME);
                let lock = directory.unlink(LOCK_NAME);
                socket && config && lock
            }
            Socket::Unclaimed => true,
            Socket::Starting(lock) => {
                let socket = directory.unlink_if(SOCKET_NAME, |stat| {
                    FileType::from_raw_mode(stat.st_mode) == FileType::Socket
                });
                let lock = directory.unlink_if(LOCK_NAME, |stat| {
                    fstat(lock).is_ok_and(|held| same_stat(&held, stat))
                });
                socket && lock
            }
            Socket::Listening(owned) => {
                directory.unlink_if(SOCKET_NAME, |stat| same_stat(owned, stat))
            }
        };
        cleaned && directory.retire()
    }
}

impl Directory {
    fn retire(self: &Arc<Self>) -> bool {
        #[cfg(feature = "control-mode")]
        {
            directories().remove(&self.identity);
            if Arc::strong_count(self) > 1 {
                // Keep the owner marker until all nested control sockets are gone.
                self.remove_on_drop.store(true, Ordering::Relaxed);
                return false;
            }
        }
        self.remove_directory()
    }

    fn unlink_if(&self, name: &str, owned: impl FnOnce(&rustix::fs::Stat) -> bool) -> bool {
        match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => owned(&stat) && self.unlink(name),
            Err(Errno::NOENT) => true,
            Err(_) => false,
        }
    }

    fn unlink(&self, name: &str) -> bool {
        matches!(
            unlinkat(&self.fd, name, AtFlags::empty()),
            Ok(()) | Err(Errno::NOENT)
        )
    }

    fn remove_directory(&self) -> bool {
        if self.has_config && !self.unlink(OWNER_NAME) {
            return false;
        }
        let Ok(held) = fstat(&self.fd) else {
            return false;
        };
        statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|entry| same_stat(&held, &entry))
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

fn same_file(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn same_stat(left: &rustix::fs::Stat, right: &rustix::fs::Stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

fn open_verified(
    parent: &OwnedFd,
    name: &OsStr,
    path: &Path,
    initial: &fs::Metadata,
    hook: impl FnOnce(&Path),
) -> io::Result<OwnedFd> {
    if initial.mode() & 0o777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    hook(path);
    let directory = fs::File::from(open_owned_directory(parent, name)?);
    let entry = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if !same_file(initial, &directory.metadata()?) || !same_stat(&fstat(&directory)?, &entry) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(directory.into())
}

/// The config and owner must remain readable even under a restrictive umask.
fn create(directory: &OwnedFd, name: &OsStr, bytes: &[u8]) -> io::Result<fs::File> {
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
    let mut file = fs::File::from(file);
    file.write_all(bytes)?;
    Ok(file)
}
