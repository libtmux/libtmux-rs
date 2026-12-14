//! One hard link to the selected socket, shared by both control clients.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{
    AtFlags, CWD, FileType, Mode, OFlags, Stat, fchmod, fstat, linkat, openat, statat,
};

use super::{Directory, PrivateDirectory, SOCKET_NAME, open_directory, same_stat};

const CLIENT: &str = "client";

pub(crate) struct ControlLink {
    directory: PrivateDirectory,
    path: PathBuf,
    socket: Stat,
    executable: Option<Stat>,
    // Remove the link before the temporary server can release its directory.
    _owner: Option<Arc<Directory>>,
}

impl ControlLink {
    pub(crate) fn new(socket: &Path) -> io::Result<Self> {
        let socket = socket.canonicalize()?;
        let parent = socket
            .parent()
            .ok_or_else(|| io::Error::other("control socket has no parent"))?;
        let owner = Directory::for_carrier(parent);
        let original = statat(CWD, &socket, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(original.st_mode) != FileType::Socket {
            return Err(io::Error::other("control endpoint is not a Unix socket"));
        }
        // A usable socket can leave too little space for a link beside it.
        let mut failure = None;
        for root in parent.ancestors() {
            match Self::link(root, &socket, original, owner.clone()) {
                Ok(link) => return Ok(link),
                Err(error) => failure = Some(error),
            }
        }
        Err(failure.unwrap_or_else(|| io::Error::other("no usable private control socket path")))
    }

    fn link(
        root: &Path,
        socket: &Path,
        original: Stat,
        owner: Option<Arc<Directory>>,
    ) -> io::Result<Self> {
        let nonce = getrandom::u32().map_err(|_| io::Error::other("no random directory name"))?;
        let name = format!(".lt-{nonce:08x}");
        let path = root.join(&name);
        std::os::unix::net::SocketAddr::from_pathname(path.join(SOCKET_NAME))?;
        let directory =
            PrivateDirectory::create(open_directory(root)?, name.into(), &path, |_| {})?;
        let link = Self {
            directory,
            path,
            socket: original,
            executable: None,
            _owner: owner,
        };
        linkat(
            CWD,
            socket,
            &link.directory.fd,
            SOCKET_NAME,
            AtFlags::empty(),
        )?;
        let linked = statat(&link.directory.fd, SOCKET_NAME, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_stat(&link.socket, &linked) {
            return Err(io::Error::other("control socket changed while pinning"));
        }
        Ok(link)
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.path.join(SOCKET_NAME)
    }

    pub(crate) fn copy_client(&mut self, source: &mut File) -> io::Result<PathBuf> {
        let mode = Mode::from_raw_mode(0o500);
        let mut copy = File::from(openat(
            &self.directory.fd,
            CLIENT,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            mode,
        )?);
        self.executable = Some(fstat(&copy)?);
        io::copy(source, &mut copy)?;
        copy.sync_all()?;
        fchmod(&copy, mode)?;
        Ok(self.path.join(CLIENT))
    }
}

impl Drop for ControlLink {
    fn drop(&mut self) {
        if let Some(copy) = &self.executable {
            self.directory
                .unlink_if(CLIENT, |entry| same_stat(copy, entry));
        }
        self.directory
            .unlink_if(SOCKET_NAME, |entry| same_stat(&self.socket, entry));
        self.directory.remove();
    }
}
