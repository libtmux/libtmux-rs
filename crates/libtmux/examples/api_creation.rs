//! Create a session and window, then split a window and a pane.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::{NewSession, NewWindow, Server, SplitDirection, SplitPane};

type ExampleError = Box<dyn Error>;

fn check(condition: bool, message: &str) -> Result<(), ExampleError> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    let receipt = server
        .new_session(NewSession::new("work").window_name("editor").command("cat"))
        .await?;
    let session = server.inspect_session(&receipt).await?;
    let window = session
        .new_window(NewWindow::new("logs").command("cat"))
        .await?;
    let pane = window
        .split(SplitPane::new(SplitDirection::Below).command("cat"))
        .await?;
    pane.split(SplitPane::new(SplitDirection::Right).command("cat"))
        .await?;
    check(
        session.windows().await?.len() == 2,
        "expected two session windows",
    )?;
    check(
        window.panes().await?.len() == 3,
        "expected three panes in split window",
    )?;
    check(
        server.panes().await?.len() == 4,
        "expected four panes on server",
    )?;
    println!("creation: 2 windows, 4 panes");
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
