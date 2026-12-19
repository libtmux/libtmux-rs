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

// tmux creates server_fd without FD_CLOEXEC, so a pane child forked by
// new-session can briefly hold the listening descriptor until closefrom()
// after the daemon itself has already exited and been reaped.
fn assert_socket_closed(alias: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if std::os::unix::net::UnixStream::connect(alias).is_err() {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "socket alias remained connectable after daemon shutdown: {}",
                alias.display()
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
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
                Ok(session.id().to_string())
            })$(.$wait)??;
        assert!(seen.starts_with('$'));
        assert!(server.sessions()$(.$wait)??.is_empty());
        assert!(matches!(
            server
                .try_with_session("error", $($asynchronous)? |_| Err::<(), _>("deliberate"))$(.$wait)?,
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
        assert_socket_closed(&alias)?;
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
        #[cfg(target_os = "linux")]
        {
            let mut deep = parent.path().canonicalize()?;
            while deep.as_os_str().len() < 4080 {
                deep.push("x".repeat((4080 - deep.as_os_str().len()).min(200)));
                fs::create_dir(&deep)?;
            }
            let result = Server::temporary_in(&deep)$(.$wait)?;
            assert!(fs::read_dir(&deep)?.next().is_none(), "leaked a private directory");
            assert_eq!(result.unwrap_err().kind(), TemporaryServerErrorKind::SocketPathTooLong);
        }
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

macro_rules! replacement {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        let parent = crate::fixture::directory()?;
        let first = Server::temporary_in(parent.path())$(.$wait)??;
        let second = Server::temporary_in(parent.path())$(.$wait)??;
        let client = first.server().clone();
        let path = client.socket_path().to_owned();
        fs::remove_file(&path)?;
        fs::hard_link(second.server().socket_path(), &path)?;
        let attempt = client.new_session("first")$(.$wait)?;
        let listed = client.sessions()$(.$wait)?;
        let raw = client.cmd(pid_command())$(.$wait)?;
        let count = second.server().sessions()$(.$wait)??.len();
        fs::remove_file(&path)?;
        first.shutdown()$(.$wait)??;
        second.shutdown()$(.$wait)??;
        assert_eq!(count, 0, "a clone created a session on the replacement");
        assert!(listed.is_err(), "listed sessions on the replacement");
        assert!(!raw.is_ok_and(|reply| reply.success()), "read the replacement PID");
        assert!(attempt.is_err(), "a private client followed the socket path");
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_client_stays_with_its_private_daemon() -> Result<(), Box<dyn std::error::Error>> {
    replacement!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_client_stays_with_its_private_daemon() -> Result<(), Box<dyn std::error::Error>> {
    replacement!(tokio.await);
    Ok(())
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
#[test]
fn cancelling_startup_removes_the_directory() -> Result<(), Box<dyn std::error::Error>> {
    let parent = crate::fixture::directory()?;
    let root = parent.path().join("root");
    fs::create_dir(&root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            result = libtmux::tokio::Server::temporary_in(&root) => {
                panic!("startup completed on its first poll: {result:?}");
            }
            () = std::future::ready(()) => {}
        }
    });
    drop(runtime);
    assert!(fs::read_dir(root)?.next().is_none());
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn cancelling_startup_preserves_a_new_listener() -> Result<(), Box<dyn std::error::Error>> {
    for moved in [false, true] {
        use std::os::unix::net::{UnixListener, UnixStream};
        let parent = crate::fixture::directory()?;
        let root = parent.path().join("root");
        fs::create_dir(&root)?;
        let mut start = Box::pin(libtmux::tokio::Server::temporary_in(&root));
        tokio::select! {
            biased;
            result = &mut start => panic!("startup finished on first poll: {result:?}"),
            () = std::future::ready(()) => {}
        }
        let socket = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Some(entry) = fs::read_dir(&root)?.next() {
                    let path = entry?.path().join("s");
                    if path.try_exists()? {
                        return Ok::<_, std::io::Error>(path);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await??;
        fs::remove_file(&socket)?;
        let _replacement = UnixListener::bind(&socket)?;
        let socket = if moved {
            let new_root = parent.path().join("moved");
            fs::rename(&root, &new_root)?;
            new_root.join(socket.strip_prefix(&root)?)
        } else {
            socket
        };
        drop(start);
        assert!(
            UnixStream::connect(&socket).is_ok(),
            "rollback removed the new listener (moved={moved})"
        );
    }
    Ok(())
}

#[cfg(feature = "control-mode")]
macro_rules! control_files {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, control::ControlMode};
        let parent = crate::fixture::directory()?;
        let guard = Server::temporary_in(parent.path())$(.$wait)??;
        let server = guard.server();
        if server.daemon_version()$(.$wait)??.managed_control_eligible(true) {
            let session = server.new_session("work")$(.$wait)??;
            let control = ControlMode::attach(server, &session.session())$(.$wait)??;
            let root = server.socket_path().parent().ok_or("missing parent")?;
            let carrier = fs::read_dir(root)?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|entry| entry.is_dir())
                .ok_or("no control link")?;
            let note = carrier.join("note");
            fs::write(&note, "caller")?;
            control.shutdown()$(.$wait)??;
            let cleanup = guard.shutdown()$(.$wait)?;
            assert_eq!(fs::read(&note)?, b"caller");
            assert_eq!(cleanup.unwrap_err().kind(), TemporaryServerErrorKind::CleanupFailed);
            assert!(!carrier.join("s").exists());
            assert!(!carrier.join("client").exists());
        } else {
            guard.shutdown()$(.$wait)??;
        }
    }};
}

#[cfg(all(feature = "control-mode", feature = "blocking"))]
#[test]
fn blocking_control_preserves_caller_files() -> Result<(), Box<dyn std::error::Error>> {
    control_files!(blocking);
    Ok(())
}

#[cfg(all(feature = "control-mode", feature = "tokio"))]
#[tokio::test]
async fn tokio_control_preserves_caller_files() -> Result<(), Box<dyn std::error::Error>> {
    control_files!(tokio.await);
    Ok(())
}

#[cfg(feature = "tokio")]
#[test]
fn cancelling_a_queued_start_does_no_filesystem_work() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::Duration;

    let parent = crate::fixture::directory()?;
    let root = parent.path().join("root");
    fs::create_dir(&root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()?;
    runtime.block_on(async {
        let (ready, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            ready.send(()).unwrap();
            waiting.recv_timeout(Duration::from_secs(10))
        });
        started.await?;
        let mut start = Box::pin(libtmux::tokio::Server::temporary_in(&root));
        tokio::select! {
            biased;
            result = &mut start => panic!("a queued start returned {result:?}"),
            () = std::future::ready(()) => {}
        }
        let queued = fs::read_dir(&root)?.next().is_none();
        drop(start);
        release.send(())?;
        blocker.await??;
        assert!(queued, "the async task prepared the directory itself");
        Ok::<_, Box<dyn std::error::Error>>(())
    })?;
    drop(runtime);
    assert!(fs::read_dir(&root)?.next().is_none());
    Ok(())
}

macro_rules! scoped_server {
    ($client:ident $(.$wait:ident, $asynchronous:ident)?) => {{
        use libtmux::$client::Server;
        let root = std::env::var_os("TMUX_TMPDIR").ok_or("missing test sandbox")?;
        let root = Path::new(&root).canonicalize()?;
        let (directory, pid) = Server::try_with_temporary($($asynchronous)? |server| {
            let directory = check_directory(&root, server.socket_path())?;
            server.new_session("private")$(.$wait)??;
            let pid = server.cmd(pid_command())$(.$wait)??.stdout().to_vec();
            Ok::<_, Box<dyn std::error::Error>>((directory, pid))
        })$(.$wait)??;
        assert_stopped(&directory, &pid)?;

        let result = Server::try_with_temporary($($asynchronous)? |server| {
            let path = server.socket_path().with_file_name("note");
            fs::write(&path, "caller").unwrap();
            Err::<(), _>(path)
        })$(.$wait)?;
        let Err(ScopeError::OperationAndCleanup { operation: note, cleanup }) = result else {
            panic!("expected both failures, got {result:?}");
        };
        assert_eq!(cleanup.kind(), TemporaryServerErrorKind::CleanupFailed);
        assert_eq!(cleanup.retained_directory(), note.parent());
        let directory = note.parent().unwrap();
        assert!(!format!("{cleanup:?} {cleanup}").contains(&*directory.to_string_lossy()));
        assert_eq!(fs::read(&note)?, b"caller");
        fs::remove_file(&note)?;
        fs::remove_dir(directory)?;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_scoped_server() -> Result<(), Box<dyn std::error::Error>> {
    scoped_server!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_scoped_server() -> Result<(), Box<dyn std::error::Error>> {
    scoped_server!(tokio.await, async);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn scoped_panic_stops_only_the_private_server() -> Result<(), Box<dyn std::error::Error>> {
    use libtmux::Server;
    let borrowed = Server::temporary()?;
    borrowed.server().new_session("live")?;
    let (send, receive) = std::sync::mpsc::channel();
    let panic = std::panic::catch_unwind(|| {
        Server::try_with_temporary(|server| -> Result<(), Box<dyn std::error::Error>> {
            server.new_session("live")?;
            let pid = server.cmd(pid_command())?.stdout().to_vec();
            send.send((server.socket_path().to_owned(), pid))?;
            panic!("stop the private body");
        })
    });
    assert!(panic.is_err());
    let (path, pid) = receive.try_recv()?;
    assert_stopped(path.parent().ok_or("missing directory")?, &pid)?;
    assert_eq!(borrowed.server().sessions()?.len(), 1);
    borrowed.shutdown()?;
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn scoped_cancellation_stops_only_the_private_server()
-> Result<(), Box<dyn std::error::Error>> {
    use libtmux::tokio::Server;
    let borrowed = Server::temporary().await?;
    borrowed.server().new_session("live").await?;
    let (send, receive) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(Server::with_temporary(async move |server| {
        server.new_session("live").await?;
        let pid = server.cmd(pid_command()).await?.stdout().to_vec();
        send.send((server.socket_path().to_owned(), pid)).unwrap();
        std::future::pending::<Result<(), libtmux::Error>>().await
    }));
    let (path, pid) = tokio::time::timeout(std::time::Duration::from_secs(10), receive).await??;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_stopped(path.parent().ok_or("missing directory")?, &pid)?;
    assert_eq!(borrowed.server().sessions().await?.len(), 1);
    borrowed.shutdown().await?;
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_nested_scopes_compile_without_turbofish() -> Result<(), libtmux::Error> {
    use libtmux::{NewSession, NewWindow, Server, SplitDirection};

    Server::with_temporary(|server| {
        let count = server.with_session(
            NewSession::new("nested").command("exec sleep 30"),
            |session| {
                session.with_window(NewWindow::new("win").command("exec sleep 30"), |window| {
                    window.with_pane(SplitDirection::Below, |_pane| Ok(2_usize))
                })
            },
        )?;
        assert_eq!(count, 2);
        Ok(())
    })
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_nested_scopes_compile_without_turbofish() -> Result<(), libtmux::Error> {
    use libtmux::tokio::{NewSession, NewWindow, Server, SplitDirection};

    Server::with_temporary(async |server| {
        let count = server
            .with_session(
                NewSession::new("nested").command("exec sleep 30"),
                async |session| {
                    session
                        .with_window(
                            NewWindow::new("win").command("exec sleep 30"),
                            async |window| {
                                window
                                    .with_pane(SplitDirection::Below, async |_pane| Ok(2_usize))
                                    .await
                            },
                        )
                        .await
                },
            )
            .await?;
        assert_eq!(count, 2);
        Ok(())
    })
    .await
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
fn run_concurrent_blocking_worker(root: &Path) -> Result<(), String> {
    use std::time::Duration;

    use libtmux::{NewSession, PaneWait, Server as BlockingServer, SessionOutcome};

    let guard = BlockingServer::temporary_in(root).map_err(|e| e.to_string())?;
    let server = guard.server();
    let pid = server.cmd(pid_command()).map_err(|e| e.to_string())?;
    let dir = check_directory(root, server.socket_path()).map_err(|e| e.to_string())?;
    let first = server
        .find_or_create_session(
            NewSession::new("work")
                .size(40, 1)
                .command("printf 'blocking-concurrent'; exec cat"),
        )
        .map_err(|e| e.to_string())?;
    let receipt = match first {
        SessionOutcome::Created(receipt) => receipt,
        SessionOutcome::Reused(_) => {
            return Err("expected Created on first blocking call".into());
        }
    };
    let second = server
        .find_or_create_session(NewSession::new("work"))
        .map_err(|e| e.to_string())?;
    match second {
        SessionOutcome::Reused(key) if key == receipt.session_key() => {}
        other => return Err(format!("expected Reused matching session, got {other:?}")),
    }
    let pane = server
        .pane_by_key(receipt.pane())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "missing blocking pane".to_owned())?;
    let waited = pane
        .wait_for_text("blocking-concurrent", Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    if waited != PaneWait::Arrived {
        return Err(format!("blocking pane wait returned {waited:?}"));
    }
    let output = server.capture(receipt.pane()).map_err(|e| e.to_string())?;
    if !String::from_utf8_lossy(&output).contains("blocking-concurrent") {
        return Err(format!("unexpected blocking output: {output:?}"));
    }
    guard.shutdown().map_err(|e| e.to_string())?;
    assert_stopped(&dir, pid.stdout()).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
async fn run_concurrent_mixed_worker(root: PathBuf) -> Result<(), String> {
    use std::time::Duration;

    use libtmux::{
        NewSession, PaneWait, ServerConfig, SessionOutcome, tokio::Server as TokioServer,
    };

    let guard = TokioServer::temporary_in(&root)
        .await
        .map_err(|e| e.to_string())?;
    let server = guard.server();
    let pid = server.cmd(pid_command()).await.map_err(|e| e.to_string())?;
    let dir = check_directory(&root, server.socket_path()).map_err(|e| e.to_string())?;
    let mixed = ServerConfig::at(server.socket_path())
        .blocking()
        .map_err(|e| e.to_string())?;
    let first = mixed
        .find_or_create_session(
            NewSession::new("work")
                .size(40, 1)
                .command("printf 'mixed-concurrent'; exec cat"),
        )
        .map_err(|e| e.to_string())?;
    let receipt = match first {
        SessionOutcome::Created(receipt) => receipt,
        SessionOutcome::Reused(_) => return Err("expected Created on first mixed call".into()),
    };
    let second = server
        .find_or_create_session(NewSession::new("work"))
        .await
        .map_err(|e| e.to_string())?;
    match second {
        SessionOutcome::Reused(key) if key == receipt.session_key() => {}
        other => return Err(format!("expected Reused matching session, got {other:?}")),
    }
    let pane = server
        .pane_by_key(receipt.pane())
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "missing mixed pane".to_owned())?;
    let waited = pane
        .wait_for_text("mixed-concurrent", Duration::from_secs(5))
        .await
        .map_err(|e| e.to_string())?;
    if waited != PaneWait::Arrived {
        return Err(format!("mixed pane wait returned {waited:?}"));
    }
    let output = server
        .capture(receipt.pane())
        .await
        .map_err(|e| e.to_string())?;
    if !String::from_utf8_lossy(&output).contains("mixed-concurrent") {
        return Err(format!("unexpected mixed output: {output:?}"));
    }
    guard.shutdown().await.map_err(|e| e.to_string())?;
    assert_stopped(&dir, pid.stdout()).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_workflows_preserve_borrowed_server_and_files()
-> Result<(), Box<dyn std::error::Error>> {
    let parent = crate::fixture::directory()?;
    let root = parent.path().canonicalize()?;
    let sentinel = root.join("caller-sentinel.txt");
    fs::write(&sentinel, b"borrowed-state")?;

    let borrowed = libtmux::Server::temporary_in(&root)?;
    let borrowed_socket = borrowed.server().socket_path().to_owned();
    let borrowed_session = borrowed.server().new_session("borrowed")?;
    let borrowed_pid = borrowed.server().cmd(pid_command())?.stdout().to_vec();

    let blocking_root = root.clone();
    let blocking_task =
        tokio::task::spawn_blocking(move || run_concurrent_blocking_worker(&blocking_root));
    let tokio_task = tokio::spawn(run_concurrent_mixed_worker(root));

    blocking_task.await??;
    tokio_task.await??;

    // Verify borrowed server, session, socket, and caller file remained intact.
    assert_eq!(fs::read(&sentinel)?, b"borrowed-state");
    assert!(borrowed_socket.exists());
    assert_eq!(borrowed.server().cmd(pid_command())?.stdout(), borrowed_pid);
    let sessions = borrowed.server().sessions()?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].name(), "borrowed");
    assert_eq!(sessions[0].id(), &borrowed_session.session());

    let borrowed_dir = borrowed_socket.parent().ok_or("missing borrowed dir")?;
    borrowed.shutdown()?;
    assert_stopped(borrowed_dir, &borrowed_pid)?;
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_server_scoped_and_with_env() -> Result<(), Box<dyn std::error::Error>> {
    let guard = libtmux::blocking::Server::temporary()?;
    let client = libtmux::blocking::Server::at(guard.server().socket_path())?;
    let session = client.scoped(|server| {
        let receipt = server.new_session("scoped-blocking")?;
        let session = server.inspect_session(&receipt)?;
        assert_eq!(session.name(), "scoped-blocking");
        assert_eq!(session.key().id_ref(), session.id());
        Ok(session)
    })?;
    assert!(guard.server().session_by_id(session.id())?.is_some());

    let receipt = guard.server().new_session("borrow-blocking")?;
    assert_eq!(receipt.session_id(), &receipt.session());
    assert_eq!(receipt.window_id(), &receipt.window());
    assert_eq!(receipt.pane().id_ref(), &receipt.pane().id());

    let error =
        libtmux::blocking::Server::with_env(|_| Ok(())).expect_err("TMUX is unset in the sandbox");
    assert!(matches!(
        error,
        libtmux::Error::InvalidServerConfiguration {
            kind: libtmux::ServerConfigurationErrorKind::NotInsideTmux,
            ..
        }
    ));
    guard.shutdown()?;
    Ok(())
}
