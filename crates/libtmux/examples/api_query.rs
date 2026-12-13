//! Filter native snapshots with typed field expressions.

use std::error::Error;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::tokio::{NewSession, Server, Session};

type ExampleError = Box<dyn Error>;

fn check(condition: bool, message: &str) -> Result<(), ExampleError> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    server
        .new_session(NewSession::new("prod-api").command("cat"))
        .await?;
    server
        .new_session(NewSession::new("dev-api").command("cat"))
        .await?;
    let sessions = server.sessions().await?;
    let fields = Session::filter_fields();
    let production = fields.session_name.starts_with("prod-");
    let selected = sessions.iter().matching(&production).exactly_one()?;
    check(
        selected.name().as_bytes() == b"prod-api",
        "wrong filtered session",
    )?;
    check(sessions.len() == 2, "filtering changed the source snapshot")?;
    println!("query: prod-api");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    // Use a private socket so this program leaves your tmux sessions alone.
    let root = std::env::var_os("TMUX_TMPDIR")
        .filter(|path| !path.is_empty())
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(root)?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    let outcome = tokio::time::timeout(Duration::from_secs(10), demonstrate(&server)).await;

    // Stop the tmux server this program started, then close the client.
    let killed = server.kill().await;
    let closed = server.shutdown().await;
    let cleanup_failed = killed.is_err() || closed.is_err();
    let mut failures = Vec::new();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(format!("example failed: {error}")),
        Err(error) => failures.push(format!("example deadline: {error}")),
    }
    if let Err(error) = killed {
        failures.push(format!("could not stop tmux: {error}"));
    }
    if let Err(error) = closed {
        failures.push(format!("could not close the client: {error}"));
    }
    if cleanup_failed {
        let retained = directory.keep();
        failures.push(format!(
            "left the temporary directory at {}",
            retained.display()
        ));
    } else if let Err(error) = directory.close() {
        failures.push(format!("could not remove the temporary directory: {error}"));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}
