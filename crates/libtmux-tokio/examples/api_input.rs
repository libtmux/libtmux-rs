//! Send literal text and a named Enter key to a ready shell.

use std::error::Error;
use std::time::Duration;

use libtmux_tokio::{NewSession, PaneWait, Server};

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
    loop {
        let lines = pane.capture().await?;
        if lines.iter().any(|line| line.as_bytes() == b"C-c is text") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    println!("input: C-c is text");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let private = Server::private().await?;
    tokio::time::timeout(Duration::from_secs(10), demonstrate(private.server())).await??;
    private.shutdown().await?;
    Ok(())
}
