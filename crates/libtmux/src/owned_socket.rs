//! Descriptor-relative cleanup of private tmux socket directories.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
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

use crate::{TemporaryServerError, TemporaryServerErrorKind};

#[cfg(feature = "control-mode")]
mod control;
#[cfg(feature = "control-mode")]
pub(crate) use control::ControlLink;

pub(crate) const SOCKET_NAME: &str = "s";
pub(crate) const CONFIG_NAME: &str = "c";
const LOCK_NAME: &str = "s.lock";
/// The sweep checks this PID before reporting an abandoned fixture.
pub(crate) const OWNER_NAME: &str = "owner";

struct PrivateDirectory {
    parent: OwnedFd,
    fd: OwnedFd,
    name: OsString,
    #[cfg(feature = "control-mode")]
    identity: (u64, u64),
}

struct Directory {
    entries: PrivateDirectory,
    has_config: bool,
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
    fn for_carrier(parent: &Path) -> Option<Arc<Self>> {
        let metadata = fs::metadata(parent).ok()?;
        directories()
            .get(&(metadata.dev(), metadata.ino()))?
            .upgrade()
    }
}

#[cfg(feature = "control-mode")]
impl Drop for Directory {
    fn drop(&mut self) {
        directories().remove(&self.entries.identity);
        if *self.remove_on_drop.get_mut() {
            self.remove_directory();
        }
    }
}

pub(crate) struct SocketFiles {
    directory: Arc<Directory>,
    socket: Socket,
    lock: Option<fs::File>,
}

enum Socket {
    Fixture,
    Unclaimed,
    Starting,
    Listening(rustix::fs::Stat),
}

impl SocketFiles {
    pub(crate) fn create_in(
        root: &Path,
        has_config: bool,
        hook: impl FnOnce(&Path),
    ) -> Result<(PathBuf, Self), TemporaryServerError> {
        let failed = || TemporaryServerError::new(TemporaryServerErrorKind::FilesystemSetupFailed);
        let root = root.canonicalize().map_err(|_| failed())?;
        let random = getrandom::u64().map_err(|_| failed())?;
        let name = OsString::from(format!("s-{random:016x}"));
        let path = root.join(&name);
        crate::config::check_socket_path(&path.join(SOCKET_NAME))
            .map_err(|_| TemporaryServerError::new(TemporaryServerErrorKind::SocketPathTooLong))?;
        let parent = open_directory(&root).map_err(|_| failed())?;
        let files = Self::create(parent, name, &path, has_config, hook).map_err(|_| failed())?;
        Ok((path, files))
    }

    fn create(
        parent: OwnedFd,
        name: OsString,
        path: &Path,
        has_config: bool,
        hook: impl FnOnce(&Path),
    ) -> io::Result<Self> {
        let entries = PrivateDirectory::create(parent, name, path, hook)?;
        let directory = Arc::new(Directory {
            entries,
            has_config,
            #[cfg(feature = "control-mode")]
            remove_on_drop: AtomicBool::new(false),
        });
        #[cfg(feature = "control-mode")]
        directories().insert(directory.entries.identity, Arc::downgrade(&directory));
        let socket = if has_config {
            Socket::Fixture
        } else {
            Socket::Unclaimed
        };
        Ok(Self {
            directory,
            socket,
            lock: None,
        })
    }

    pub(crate) fn prepare(&mut self, config: Option<&[u8]>) -> io::Result<()> {
        let fd = &self.directory.entries.fd;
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
            self.lock = Some(create(fd, OsStr::new(LOCK_NAME), &[])?);
            self.socket = Socket::Starting;
        }
        Ok(())
    }

    pub(crate) fn is_fixture(&self) -> bool {
        matches!(self.socket, Socket::Fixture)
    }

    pub(crate) fn socket_entry(&self) -> Option<rustix::fs::Stat> {
        let stat = statat(
            &self.directory.entries.fd,
            SOCKET_NAME,
            AtFlags::SYMLINK_NOFOLLOW,
        )
        .ok()?;
        (FileType::from_raw_mode(stat.st_mode) == FileType::Socket).then_some(stat)
    }

    pub(crate) fn remember_socket(&mut self, owned: rustix::fs::Stat) -> bool {
        if !self
            .socket_entry()
            .is_some_and(|stat| same_stat(&stat, &owned))
        {
            self.disown_socket();
            return false;
        }
        self.socket = Socket::Listening(owned);
        true
    }

    pub(crate) fn disown_socket(&mut self) {
        if !matches!(self.socket, Socket::Fixture) {
            self.socket = Socket::Unclaimed;
        }
    }

    pub(crate) fn cleanup(&self, path: &Path) -> bool {
        let directory = &self.directory.entries;
        let cleaned = match &self.socket {
            Socket::Fixture => {
                let socket = directory.unlink(SOCKET_NAME);
                let config = directory.unlink(CONFIG_NAME);
                let lock = directory.unlink(LOCK_NAME);
                socket && config && lock
            }
            Socket::Unclaimed => true,
            Socket::Starting => {
                // Cancellation can precede the PID reply. After reaping the
                // child, a listening socket can only belong to someone else.
                directory.unlink_if(SOCKET_NAME, |stat| {
                    FileType::from_raw_mode(stat.st_mode) == FileType::Socket
                        && statat(rustix::fs::CWD, path, AtFlags::SYMLINK_NOFOLLOW)
                            .is_ok_and(|entry| same_stat(stat, &entry))
                        && socket_closed(path)
                        && self.socket_entry().is_some_and(|now| same_stat(stat, &now))
                })
            }
            Socket::Listening(owned) => {
                directory.unlink_if(SOCKET_NAME, |stat| same_stat(owned, stat))
            }
        };
        let lock = self.lock.as_ref().is_none_or(|lock| {
            directory.unlink_if(LOCK_NAME, |stat| {
                fstat(lock).is_ok_and(|held| same_stat(&held, stat))
            })
        });
        cleaned && lock && self.directory.retire()
    }
}

impl Directory {
    fn retire(self: &Arc<Self>) -> bool {
        #[cfg(feature = "control-mode")]
        {
            directories().remove(&self.entries.identity);
            if Arc::strong_count(self) > 1 {
                // Keep the owner marker until all nested control sockets are gone.
                self.remove_on_drop.store(true, Ordering::Relaxed);
                return false;
            }
        }
        self.remove_directory()
    }

    fn remove_directory(&self) -> bool {
        (!self.has_config || self.entries.unlink(OWNER_NAME)) && self.entries.remove()
    }
}

impl PrivateDirectory {
    fn create(
        parent: OwnedFd,
        name: OsString,
        path: &Path,
        hook: impl FnOnce(&Path),
    ) -> io::Result<Self> {
        mkdirat(&parent, &name, Mode::from_raw_mode(0o700))?;
        let initial = fs::symlink_metadata(path)?;
        if !initial.is_dir() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fd = match open_verified(&parent, &name, path, &initial, hook) {
            Ok(fd) => fd,
            Err(error) => {
                // Opening the new directory can exhaust the descriptor table.
                // A metadata check and rmdir need no further descriptor.
                if fs::symlink_metadata(path).is_ok_and(|entry| same_file(&initial, &entry)) {
                    unlinkat(&parent, &name, AtFlags::REMOVEDIR)?;
                }
                return Err(error);
            }
        };
        Ok(Self {
            parent,
            fd,
            name,
            #[cfg(feature = "control-mode")]
            identity: (initial.dev(), initial.ino()),
        })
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

    fn remove(&self) -> bool {
        let Ok(held) = fstat(&self.fd) else {
            return false;
        };
        statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|entry| same_stat(&held, &entry))
            && unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR).is_ok()
    }
}

pub(crate) fn open_unix_socket(nonblocking: bool) -> rustix::io::Result<OwnedFd> {
    use rustix::net::{AddressFamily, SocketType};

    #[cfg(not(any(target_vendor = "apple", target_os = "aix", target_os = "haiku")))]
    {
        use rustix::net::{SocketFlags, socket_with};

        let flags = if nonblocking {
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC
        } else {
            SocketFlags::CLOEXEC
        };
        socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)
    }

    #[cfg(any(target_vendor = "apple", target_os = "aix", target_os = "haiku"))]
    {
        use rustix::io::{FdFlags, fcntl_setfd, ioctl_fionbio};
        use rustix::net::socket;

        let client = socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
        fcntl_setfd(&client, FdFlags::CLOEXEC)?;
        if nonblocking {
            ioctl_fionbio(&client, true)?;
        }
        Ok(client)
    }
}

pub(crate) fn socket_closed(path: &Path) -> bool {
    use rustix::net::{SocketAddrUnix, connect};

    match fs::metadata(path) {
        Ok(metadata) if !metadata.file_type().is_socket() => return true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(_) => return false,
        Ok(_) => {}
    }
    let Ok(client) = open_unix_socket(true) else {
        return false;
    };
    let Ok(address) = SocketAddrUnix::new(path) else {
        return false;
    };
    matches!(
        connect(&client, &address),
        Err(Errno::NOENT | Errno::CONNREFUSED)
    )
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
