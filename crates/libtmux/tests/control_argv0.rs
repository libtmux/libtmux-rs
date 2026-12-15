//! Both clients preserve original `argv[0]` when pinning control executables.

#[cfg(any(feature = "blocking", feature = "tokio"))]
use std::ffi::OsStr;
#[cfg(any(feature = "blocking", feature = "tokio"))]
use std::os::unix::process::CommandExt as _;
#[cfg(any(feature = "blocking", feature = "tokio"))]
use std::path::Path;
#[cfg(any(feature = "blocking", feature = "tokio"))]
use std::process::Command as ProcessCommand;
use std::process::ExitCode;

#[cfg(any(feature = "blocking", feature = "tokio"))]
const RUN_DRIVER_ARG: &str = "--run-driver";
#[cfg(any(feature = "blocking", feature = "tokio"))]
const SHIM_REAL_TMUX_ENV: &str = "LIBTMUX_ARGV0_SHIM_REAL_TMUX";

#[cfg(any(feature = "blocking", feature = "tokio"))]
fn run_shim(real_tmux: &OsStr) -> ExitCode {
    let mut arguments = std::env::args_os();
    let Some(program) = arguments.next() else {
        eprintln!("control_argv0 shim invoked without argv[0]");
        return ExitCode::FAILURE;
    };
    let program_path = Path::new(&program);
    if program_path.file_name() != Some(OsStr::new("tmux")) {
        eprintln!(
            "pinned control executable lost argv[0] basename: {}",
            program_path.display()
        );
        return ExitCode::FAILURE;
    }
    let Some(parent) = program_path.parent() else {
        eprintln!(
            "pinned control executable lost argv[0] parent: {}",
            program_path.display()
        );
        return ExitCode::FAILURE;
    };
    if !parent.join("sibling-marker").is_file() {
        eprintln!(
            "pinned control executable lost sibling directory beside argv[0]: {}",
            parent.display()
        );
        return ExitCode::FAILURE;
    }
    let error = ProcessCommand::new(real_tmux).args(arguments).exec();
    eprintln!("failed to exec real tmux: {error}");
    ExitCode::FAILURE
}

#[cfg(feature = "blocking")]
fn attach_blocking(socket: &Path, shim: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use libtmux::blocking::{Server, control::ControlMode};
    use libtmux::since;

    let server = Server::builder()
        .socket_path(socket)
        .tmux_executable(shim)
        .build()?;
    let version = server.daemon_version()?;
    if !version.has_behavior(&since::CONTROL_ACQUISITION) {
        eprintln!("control acquisition needs a newer tmux; blocking case skipped");
        server.shutdown()?;
        return Ok(());
    }
    let session = server
        .session("argv0-control")?
        .ok_or("missing fixture session")?;
    let control = ControlMode::attach(&server, session.id())?;
    let (sender, events) = control.split();
    let pong = sender.send(libtmux::Command::new("display-message").arg("-p").arg("ok"))?;
    assert!(pong.succeeded());
    drop(sender);
    events.shutdown()?;
    server.shutdown()?;
    Ok(())
}

#[cfg(feature = "tokio")]
fn attach_tokio(socket: &Path, shim: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use libtmux::since;
    use libtmux::tokio::{Server, control::ControlMode};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let server = Server::builder()
            .socket_path(socket)
            .tmux_executable(shim)
            .build()?;
        let version = server.daemon_version().await?;
        if !version.has_behavior(&since::CONTROL_ACQUISITION) {
            eprintln!("control acquisition needs a newer tmux; tokio case skipped");
            server.shutdown().await?;
            return Ok(());
        }
        let session = server
            .session("argv0-control")
            .await?
            .ok_or("missing fixture session")?;
        let control = ControlMode::attach(&server, session.id()).await?;
        let (sender, events) = control.split();
        let pong = sender
            .send(libtmux::Command::new("display-message").arg("-p").arg("ok"))
            .await?;
        assert!(pong.succeeded());
        drop(sender);
        events.shutdown().await?;
        server.shutdown().await?;
        Ok(())
    })
}

#[cfg(any(feature = "blocking", feature = "tokio"))]
fn run_drivers(socket: &Path, shim: &Path) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "blocking")]
    attach_blocking(socket, shim)?;
    #[cfg(feature = "tokio")]
    attach_tokio(socket, shim)?;
    Ok(())
}

#[cfg(any(feature = "blocking", feature = "tokio"))]
fn run_suite() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "blocking")]
    use libtmux::blocking::test::TestServer;
    #[cfg(all(not(feature = "blocking"), feature = "tokio"))]
    use libtmux::tokio::test::TestServer;

    #[cfg(feature = "blocking")]
    let (guard, real_tmux, socket) = {
        let guard = TestServer::new()?;
        let _session = guard.session("argv0-control")?;
        let real_tmux = guard
            .server()
            .resolved_tmux_executable()
            .ok_or("missing real tmux")?;
        let socket = guard.socket_path().to_path_buf();
        (guard, real_tmux, socket)
    };
    #[cfg(all(not(feature = "blocking"), feature = "tokio"))]
    let (runtime, guard, real_tmux, socket) = {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (guard, real_tmux, socket) = runtime.block_on(async {
            let guard = TestServer::new().await?;
            let _session = guard.session("argv0-control").await?;
            let real_tmux = guard
                .server()
                .resolved_tmux_executable()
                .ok_or("missing real tmux")?;
            let socket = guard.socket_path().to_path_buf();
            Ok::<_, Box<dyn std::error::Error>>((guard, real_tmux, socket))
        })?;
        (runtime, guard, real_tmux, socket)
    };

    let fixture_dir = socket.parent().ok_or("missing fixture directory")?;
    let dir = tempfile::tempdir_in(fixture_dir)?;
    let shim = dir.path().join("tmux");
    let exe = std::env::current_exe()?;
    std::os::unix::fs::symlink(&exe, &shim)?;
    std::fs::write(dir.path().join("sibling-marker"), b"ok")?;

    let status = ProcessCommand::new(&exe)
        .arg(RUN_DRIVER_ARG)
        .arg(&socket)
        .arg(&shim)
        .env(SHIM_REAL_TMUX_ENV, &real_tmux)
        .status()?;

    drop(dir);

    #[cfg(feature = "blocking")]
    guard.shutdown()?;
    #[cfg(all(not(feature = "blocking"), feature = "tokio"))]
    runtime.block_on(guard.shutdown())?;

    if !status.success() {
        return Err(format!("control_argv0 driver failed with {status}").into());
    }
    Ok(())
}

#[cfg(any(feature = "blocking", feature = "tokio"))]
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == RUN_DRIVER_ARG) {
        if let (Some(socket), Some(shim)) = (args.get(2), args.get(3)) {
            if let Err(error) = run_drivers(Path::new(socket), Path::new(shim)) {
                eprintln!("control_argv0 driver error: {error}");
                return ExitCode::FAILURE;
            }
            return ExitCode::SUCCESS;
        }
        eprintln!("control_argv0 missing driver arguments");
        return ExitCode::FAILURE;
    }

    if let Some(real_tmux) = std::env::var_os(SHIM_REAL_TMUX_ENV) {
        return run_shim(&real_tmux);
    }

    match run_suite() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("control_argv0 suite error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(feature = "blocking", feature = "tokio")))]
fn main() -> ExitCode {
    ExitCode::SUCCESS
}
