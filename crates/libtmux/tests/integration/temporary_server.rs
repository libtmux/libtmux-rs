//! Public ownership through either driver, without fixture features.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use libtmux::{ScopeError, TemporaryServerErrorKind};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};

fn check_directory(root: &Path, socket: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let directory = socket.parent().ok_or("missing socket parent")?;
    assert_eq!(directory.parent(), Some(root));
    assert_eq!(fs::metadata(directory)?.permissions().mode() & 0o777, 0o700);
    assert!(socket.exists());
    Ok(directory.to_owned())
}

fn assert_stopped(directory: &Path, pid: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let pid = std::str::from_utf8(pid)?.trim().parse::<i32>()?;
    let pid = Pid::from_raw(pid).ok_or("invalid tmux PID")?;
    assert_eq!(test_kill_process(pid), Err(Errno::SRCH));
    assert!(!directory.try_exists()?);
    Ok(())
}

fn pid_command() -> libtmux::Command {
    libtmux::Command::new("display-message")
        .arg("-p")
        .arg("#{pid}")
}

macro_rules! isolated_servers {
    ($client:ident $(.$wait:ident, $asynchronous:ident)?) => {{
        use libtmux::$client::Server;
        let parent = crate::fixture::directory()?;
        let root = parent.path().canonicalize()?;
        fs::write(root.join("s"), "caller")?;
        let guard = Server::temporary_in(&root)$(.$wait)??;
        let other = Server::temporary_in(&root)$(.$wait)??;
        let server = guard.server();
        let first = check_directory(&root, server.socket_path())?;
        let second = check_directory(&root, other.server().socket_path())?;
        assert_ne!(first, second);
        assert!(server.sessions()$(.$wait)??.is_empty());
        let pid = server.cmd(pid_command())$(.$wait)??;
        let other_pid = other.server().cmd(pid_command())$(.$wait)??;
        assert_ne!(pid.stdout(), other_pid.stdout());
        let seen = server
            .with_session("scope", $($asynchronous)? |session| {
                Ok::<_, libtmux::Error>(session.id().to_string())
            })$(.$wait)??;
        assert!(seen.starts_with('$'));
        assert!(server.sessions()$(.$wait)??.is_empty());
        assert!(matches!(
            server
                .with_session("error", $($asynchronous)? |_| Err::<(), _>("deliberate"))$(.$wait)?,
            Err(ScopeError::Operation("deliberate"))
        ));
        assert!(server.sessions()$(.$wait)??.is_empty());
        server.new_session("live")$(.$wait)??;
        other.server().new_session("live")$(.$wait)??;
        let alias = root.join("alias");
        fs::hard_link(server.socket_path(), &alias)?;
        fs::remove_file(server.socket_path())?;
        let escaped = server.clone();
        guard.shutdown()$(.$wait)??;
        assert_stopped(&first, pid.stdout())?;
        assert!(std::os::unix::net::UnixStream::connect(&alias).is_err());
        fs::remove_file(alias)?;
        assert!(escaped.new_session("revive")$(.$wait)?.is_err());
        assert_eq!(other.server().sessions()$(.$wait)??.len(), 1);
        let closed = other.server().clone();
        drop(other);
        assert_stopped(&second, other_pid.stdout())?;
        assert!(matches!(
            closed.cmd(pid_command())$(.$wait)?,
            Err(libtmux::Error::ExecutorShutdown { .. })
        ));
        assert_eq!(fs::read(root.join("s"))?, b"caller");
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_temporary_server() -> Result<(), Box<dyn std::error::Error>> {
    isolated_servers!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_temporary_server() -> Result<(), Box<dyn std::error::Error>> {
    isolated_servers!(tokio.await, async);
    Ok(())
}

macro_rules! caller_files {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        let parent = crate::fixture::directory()?;
        let missing = parent.path().join("missing");
        assert_eq!(
            Server::temporary_in(&missing)$(.$wait)?.unwrap_err().kind(),
            TemporaryServerErrorKind::FilesystemSetupFailed
        );
        assert!(!missing.exists());
        let long = parent.path().join("x".repeat(100));
        fs::create_dir(&long)?;
        assert_eq!(
            Server::temporary_in(&long)$(.$wait)?.unwrap_err().kind(),
            TemporaryServerErrorKind::SocketPathTooLong
        );
        assert_eq!(fs::read_dir(&long)?.count(), 0);
        let guard = Server::temporary_in(parent.path())$(.$wait)??;
        let socket = guard.server().socket_path().to_owned();
        let directory = socket.parent().ok_or("missing socket parent")?;
        let note = directory.join("note");
        fs::write(&note, "caller")?;
        assert_eq!(
            guard.shutdown()$(.$wait)?.unwrap_err().kind(),
            TemporaryServerErrorKind::CleanupFailed
        );
        assert_eq!(fs::read(note)?, b"caller");
        assert!(!socket.exists());

        let guard = Server::temporary_in(parent.path())$(.$wait)??;
        let socket = guard.server().socket_path().to_owned();
        fs::remove_file(&socket)?;
        let replacement = std::os::unix::net::UnixListener::bind(&socket)?;
        assert_eq!(
            guard.shutdown()$(.$wait)?.unwrap_err().kind(),
            TemporaryServerErrorKind::CleanupFailed
        );
        assert!(socket.exists());
        drop(replacement);
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_respects_caller_files() -> Result<(), Box<dyn std::error::Error>> {
    caller_files!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_respects_caller_files() -> Result<(), Box<dyn std::error::Error>> {
    caller_files!(tokio.await);
    Ok(())
}

#[cfg(feature = "tokio")]
#[test]
fn drop_after_runtime_shutdown() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let parent = crate::fixture::directory()?;
    let guard = runtime.block_on(libtmux::tokio::Server::temporary_in(parent.path()))?;
    let directory = guard
        .server()
        .socket_path()
        .parent()
        .ok_or("missing socket parent")?
        .to_owned();
    let pid = runtime.block_on(guard.server().cmd(pid_command()))?;
    runtime.block_on(guard.server().new_session("live"))?;
    drop(runtime);
    drop(guard);
    assert_stopped(&directory, pid.stdout())?;
    Ok(())
}

// The descriptor limit belongs to a process, so run this case in its own.
#[cfg(all(feature = "blocking", target_os = "linux"))]
#[test]
fn startup_with_one_free_descriptor() -> Result<(), Box<dyn std::error::Error>> {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    const CHILD: &str = "LIBTMUX_TEST_GUARD_LOW_FDS";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "temporary_server::startup_with_one_free_descriptor",
            ])
            .env(CHILD, "1")
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let parent = crate::fixture::directory()?;
    let root = parent.path().join("root");
    fs::create_dir(&root)?;
    let original = getrlimit(Resource::Nofile);
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(4),
            ..original
        },
    )?;
    let result = libtmux::blocking::Server::temporary_in(&root);
    setrlimit(Resource::Nofile, original)?;
    assert_eq!(
        result.unwrap_err().kind(),
        TemporaryServerErrorKind::FilesystemSetupFailed
    );
    assert!(fs::read_dir(root)?.next().is_none());
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn cancelling_startup_removes_the_directory() -> Result<(), Box<dyn std::error::Error>> {
    let parent = crate::fixture::directory()?;
    let root = parent.path().join("root");
    fs::create_dir(&root)?;
    tokio::select! {
        biased;
        result = libtmux::tokio::Server::temporary_in(&root) => {
            panic!("startup completed on its first poll: {result:?}");
        }
        () = std::future::ready(()) => {}
    }
    assert!(fs::read_dir(root)?.next().is_none());
    Ok(())
}
