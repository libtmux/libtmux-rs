use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::blocking::internal::launch::LaunchContext;
use crate::control_executable::Executable;
use crate::owned_socket::ControlLink;

pub(super) struct PinnedEndpoint {
    link: ControlLink,
    executable: PathBuf,
    arg0: OsString,
    wrapper: Option<PathBuf>,
}

impl PinnedEndpoint {
    pub(super) fn new(socket: &Path, launch: &LaunchContext) -> io::Result<Self> {
        let mut link = ControlLink::new(socket)?;
        let source_path = launch.resolved_executable().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "control executable was not found")
        })?;
        let mut original = checked_file(&source_path)?;
        let arg0 = source_path.clone().into_os_string();
        let wrapper =
            (Executable::inspect(&original)? == Executable::Script).then_some(source_path);
        let executable = link.copy_client(&mut original)?;
        Ok(Self {
            link,
            executable,
            arg0,
            wrapper,
        })
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.link.socket()
    }

    pub(super) fn executable(&self) -> &Path {
        &self.executable
    }

    pub(super) fn arg0(&self) -> &OsStr {
        &self.arg0
    }

    pub(super) fn wrapper(&self) -> Option<&Path> {
        self.wrapper.as_deref()
    }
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
