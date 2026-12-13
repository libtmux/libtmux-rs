use std::ffi::OsStr;
use std::fs::{File, Permissions};
use std::io;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::SocketAddr;
use std::path::{Path, PathBuf};

use crate::control_executable::Executable;

pub(super) struct PinnedEndpoint {
    directory: tempfile::TempDir,
    // Release the socket link before the fixture can remove its parent.
    #[cfg(feature = "test-support")]
    _fixture: Option<std::sync::Arc<crate::fixture_file::Directory>>,
    executable: PathBuf,
    wrapper: Option<PathBuf>,
}

impl PinnedEndpoint {
    pub(super) fn new(socket: &Path, executable: &OsStr) -> io::Result<Self> {
        let socket = socket.canonicalize()?;
        let parent = socket
            .parent()
            .ok_or_else(|| io::Error::other("socket has no parent"))?;
        #[cfg(feature = "test-support")]
        let fixture = crate::fixture_file::Directory::for_carrier(parent);
        let metadata = std::fs::symlink_metadata(&socket)?;
        if !metadata.file_type().is_socket() {
            return Err(io::Error::other("control endpoint is not a Unix socket"));
        }
        let mut failure = None;
        for parent in parent.ancestors() {
            let directory = match tempfile::Builder::new()
                .prefix(".lt-")
                .permissions(Permissions::from_mode(0o700))
                .tempdir_in(parent)
            {
                Ok(directory) => directory,
                Err(error) => {
                    failure = Some(error);
                    continue;
                }
            };
            let link = directory.path().join("s");
            if let Err(error) =
                SocketAddr::from_pathname(&link).and_then(|_| std::fs::hard_link(&socket, &link))
            {
                failure = Some(error);
                continue;
            }
            let linked = std::fs::symlink_metadata(&link)?;
            if !linked.file_type().is_socket()
                || (metadata.dev(), metadata.ino()) != (linked.dev(), linked.ino())
            {
                return Err(io::Error::other("control socket changed while pinning"));
            }
            let (mut original, source_path) = open_executable(executable)?;
            let wrapper =
                (Executable::inspect(&original)? == Executable::Script).then_some(source_path);
            let executable = directory.path().join("client");
            let mut copy = File::options()
                .write(true)
                .create_new(true)
                .open(&executable)?;
            io::copy(&mut original, &mut copy)?;
            drop(copy);
            std::fs::set_permissions(&executable, Permissions::from_mode(0o500))?;
            return Ok(Self {
                directory,
                #[cfg(feature = "test-support")]
                _fixture: fixture,
                executable,
                wrapper,
            });
        }
        Err(failure.unwrap_or_else(|| io::Error::other("no usable private control socket path")))
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.directory.path().join("s")
    }
    pub(super) fn executable(&self) -> &Path {
        &self.executable
    }

    pub(super) fn wrapper(&self) -> Option<&Path> {
        self.wrapper.as_deref()
    }
}

fn open_executable(executable: &OsStr) -> io::Result<(File, PathBuf)> {
    let path = Path::new(executable);
    if path.components().count() > 1 || path.is_absolute() {
        return checked_file(path).map(|file| (file, path.to_owned()));
    }
    let mut failure = None;
    for directory in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = directory.join(path);
        match checked_file(&candidate) {
            Ok(file) => return Ok((file, candidate)),
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "control executable was not found")
    }))
}

fn checked_file(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "control executable is not an executable file",
        ));
    }
    Ok(file)
}
