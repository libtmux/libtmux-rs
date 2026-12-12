//! Scratch directories for tests that need files outside a `TestServer`.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

const ROOT: &str = "/tmp/libtmux-rs-test";

/// Cargo's runner owns its directory before the test starts and after it exits.
fn runner_directory() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("LIBTMUX_TEST_SANDBOX")?);
    if path.parent() != Some(Path::new(ROOT)) || std::env::var_os("TMUX_TMPDIR")? != path {
        return None;
    }
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.mode() & 0o777 != 0o700
    {
        return None;
    }
    let owner = fs::read_to_string(path.join("owner")).ok()?;
    let parent = rustix::process::getppid()?.as_raw_nonzero().get();
    (owner.trim().parse::<i32>().ok()? == parent).then_some(path)
}

pub(crate) fn directory() -> io::Result<tempfile::TempDir> {
    let runner = runner_directory();
    if runner.is_none() {
        // Packaged tests have no runner. An alternate TMPDIR may also
        // put the runner outside the root reserved for fixture sockets.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(ROOT)?;
    }
    let parent = runner.as_deref().unwrap_or_else(|| Path::new(ROOT));
    let mode = fs::Permissions::from_mode(0o700);
    let directory = tempfile::Builder::new()
        .permissions(mode.clone())
        .tempdir_in(parent)?;
    fs::set_permissions(directory.path(), mode)?;
    if runner.is_none() {
        let mut owner = fs::File::create_new(directory.path().join("owner"))?;
        owner.set_permissions(fs::Permissions::from_mode(0o600))?;
        write!(owner, "{}", std::process::id())?;
    }
    Ok(directory)
}
