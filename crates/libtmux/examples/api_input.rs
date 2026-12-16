//! Send literal text and a named Enter key to a ready shell.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::{NewSession, PaneWait, Server};

type ExampleError = Box<dyn Error>;

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    let receipt = server
        .new_session(NewSession::new("input").command("env ENV=/dev/null PS1='api-ready> ' sh"))
        .await?;
    let session = server.inspect_session(&receipt).await?;
    let panes = session.panes().await?;
    let pane = panes.first().ok_or("session has no pane")?;
    if pane
        .wait_for_text("api-ready>", Duration::from_secs(5))
        .await?
        != PaneWait::Arrived
    {
        return Err("shell prompt did not become ready".into());
    }
    pane.send_keys("printf '\\nC-c is text\\n'").await?;
    pane.send_key_names(["Enter"]).await?;
    if pane
        .wait_until(Duration::from_secs(5), |lines| {
            lines.iter().any(|line| line.as_bytes() == b"C-c is text")
        })
        .await?
        != PaneWait::Arrived
    {
        return Err("submitted line did not appear".into());
    }
    println!("input: C-c is text");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    Server::try_with_temporary(async |server| -> Result<(), ExampleError> {
        tokio::time::timeout(Duration::from_secs(10), demonstrate(server))
            .await
            .map_err(|error| format!("example deadline: {error}"))??;
        Ok(())
    })
    .await?;
    Ok(())
}
