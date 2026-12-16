//! Shared helpers for the tests that start the installed command.

#![allow(
    dead_code,
    reason = "shared test support helpers are compiled into multiple integration test binaries"
)]

use std::ffi::OsString;
use std::path::Path;

const SERVER_VARIABLES: [&str; 5] = [
    "TMUX",
    "TMUX_PANE",
    "LIBTMUX_SOCKET",
    "LIBTMUX_SOCKET_PATH",
    "LIBTMUX_SOCKET_NAME",
];

pub(crate) fn clear_server_variables(command: &mut std::process::Command) {
    for name in SERVER_VARIABLES {
        command.env_remove(name);
    }
}

/// Resolve the backend before putting a tracing wrapper named tmux on PATH.
pub(crate) fn wrapper_backend(guard: &libtmux::tokio::test::TestServer) -> std::path::PathBuf {
    guard
        .server()
        .resolved_tmux_executable()
        .expect("fixture tmux executable resolves")
}

/// Put the selected fixture executable on a child CLI's native lookup path.
pub(crate) fn tmux_path(directory: &Path, executable: impl AsRef<Path>) -> OsString {
    let executable = executable.as_ref();
    let executable = if executable.components().count() > 1 {
        executable.to_owned()
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join(executable))
            .find(|candidate| candidate.is_file())
            .expect("selected tmux is on PATH")
    }
    .canonicalize()
    .expect("selected tmux path");
    let bin = tempfile::Builder::new()
        .prefix("tmux-path-")
        .tempdir_in(directory)
        .expect("private executable directory")
        .keep();
    std::os::unix::fs::symlink(executable, bin.join("tmux")).expect("selected tmux alias");
    std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .expect("child executable search path")
}

/// Refuse to start a child when the sandbox did not reach this process,
/// naming the variable at fault and never its value.
pub(crate) fn require_sandbox() {
    use std::os::unix::fs::PermissionsExt as _;

    for name in SERVER_VARIABLES {
        assert!(
            std::env::var_os(name).is_none(),
            "{name} is set; run through the sandbox runner",
        );
    }
    let marker = std::env::var_os("LIBTMUX_TEST_SANDBOX")
        .expect("LIBTMUX_TEST_SANDBOX is unset; run through the sandbox runner");
    let directory = std::env::var_os("TMUX_TMPDIR")
        .expect("TMUX_TMPDIR is unset; run through the sandbox runner");
    assert!(
        marker == directory,
        "TMUX_TMPDIR and LIBTMUX_TEST_SANDBOX disagree; run through the sandbox runner"
    );
    let directory = Path::new(&directory);
    assert!(
        directory.is_absolute(),
        "TMUX_TMPDIR is relative; run through the sandbox runner"
    );
    let metadata = std::fs::metadata(directory).expect("TMUX_TMPDIR is inaccessible");
    assert!(
        metadata.is_dir() && metadata.permissions().mode() & 0o7777 == 0o700,
        "TMUX_TMPDIR must be a private directory with mode 0700"
    );
}

/// What a child started from `env_clear()` keeps of the sandbox: the caller's
/// matching markers, so a command that names no socket cannot reach `/tmp`.
pub(crate) fn kept_environment() -> Vec<(&'static str, OsString)> {
    require_sandbox();
    ["TMUX_TMPDIR", "LIBTMUX_TEST_SANDBOX"]
        .into_iter()
        .map(|name| {
            (
                name,
                std::env::var_os(name).expect("validated sandbox marker"),
            )
        })
        .collect()
}
