use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::control_executable::Executable;
use crate::owned_socket::ControlLink;

pub(super) struct PinnedEndpoint {
    link: ControlLink,
    executable: PathBuf,
    wrapper: Option<PathBuf>,
}

impl PinnedEndpoint {
    pub(super) fn new(socket: &Path, executable: &OsStr) -> io::Result<Self> {
        let mut link = ControlLink::new(socket)?;
        let (mut original, source_path) = open_executable(executable)?;
        let wrapper =
            (Executable::inspect(&original)? == Executable::Script).then_some(source_path);
        let executable = link.copy_client(&mut original)?;
        Ok(Self {
            link,
            executable,
            wrapper,
        })
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.link.socket()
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
