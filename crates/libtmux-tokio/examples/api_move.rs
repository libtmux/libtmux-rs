//! Move a window to a chosen index in another session.

use std::error::Error;
use std::time::Duration;

use libtmux_tokio::{NewSession, NewWindow, Server};

async fn demonstrate(server: &Server) -> Result<(), Box<dyn Error>> {
    let source = server
        .new_session(NewSession::new("work").command("cat"))
        .await?;
    let source = server.inspect_session(&source).await?;
    let destination = server
        .new_session(NewSession::new("review").command("cat"))
        .await?;
    let destination = server.inspect_session(&destination).await?;
    let window = source
        .new_window(NewWindow::new("logs").command("cat"))
        .await?;
    let pane = window
        .active_pane()
        .await?
        .ok_or("the logs window has no pane")?;

    let mut link = window.link();
    link.move_to(&destination, 3).await?;

    let moved = destination
        .window_at(3)
        .await?
        .ok_or("the destination window is missing")?;
    let moved_pane = moved
        .active_pane()
        .await?
        .ok_or("the destination window has no pane")?;
    if moved.id() != window.id()
        || moved_pane.id() != pane.id()
        || source.window(b"logs").await?.is_some()
    {
        return Err("the move did not preserve the window and pane at the new placement".into());
    }
    println!("move: {} at review:3", moved.name().to_string_lossy());
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let private = Server::private().await?;
    tokio::time::timeout(Duration::from_secs(10), demonstrate(private.server())).await??;
    private.shutdown().await?;
    Ok(())
}
