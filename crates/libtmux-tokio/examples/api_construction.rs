//! Construct a server handle, then start its private daemon.

use std::error::Error;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use libtmux_tokio::{NewSession, Server};

type ExampleError = Box<dyn Error + Send + Sync>;

fn check(condition: bool, message: &str) -> Result<(), ExampleError> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    check(!server.is_alive().await, "construction started a daemon")?;
    check(
        server.config_file() == Some(std::path::Path::new("/dev/null")),
        "wrong config path",
    )?;
    let receipt = server
        .new_session(NewSession::new("work").command("cat"))
        .await?;
    let session = server.inspect_session(&receipt).await?;
    check(
        server.is_alive().await,
        "new_session did not start a daemon",
    )?;
    check(session.name().as_bytes() == b"work", "wrong session name")?;
    println!("construction: private daemon started by new_session");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    // Use a private socket so this program never touches a tmux you already run.
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    // Keep the cold socket available for cleanup if the demonstration panics.
    let client = server.clone();
    let outcome = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(10), demonstrate(&client)).await??;
        Ok::<(), ExampleError>(())
    })
    .await;

    // Stop the tmux server this program started, then release the client.
    let killed = server.kill().await;
    let closed = server.shutdown().await;
    let cleanup_failed = killed.is_err() || closed.is_err();
    let mut failures = Vec::new();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(format!("example failed: {error}")),
        Err(error) => failures.push(format!("example task failed: {error}")),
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
        Err(failures.join(". ").into())
    }
}
