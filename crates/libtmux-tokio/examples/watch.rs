//! Watch tmux report a window rename.
//!
//! Needs tmux 3.7 or newer and the `control-mode` feature.

use std::error::Error;
use std::time::Duration;

use libtmux_tokio::control::{ControlMode, Event};
use libtmux_tokio::{NewSession, Server};

async fn demonstrate(server: &Server) -> Result<(), Box<dyn Error>> {
    let receipt = server
        .new_session(
            NewSession::new("work")
                .window_name("staging")
                .command("cat"),
        )
        .await?;
    let session = server.inspect_session(&receipt).await?;
    let mut window = session
        .active_window()
        .await?
        .ok_or("the session has no window")?;
    let window_id = window.id().clone();
    let mut control = ControlMode::attach(server, session.id()).await?;

    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        window.rename("review").await?;
        while let Some(event) = control.next_event().await {
            match event? {
                Event::WindowRenamed { window, name }
                    if window == window_id && name.as_bytes() == b"review" =>
                {
                    println!("watch: window renamed to {}", name.to_string_lossy());
                    return Ok::<_, Box<dyn Error>>(());
                }
                _ => {}
            }
        }
        Err("the control connection closed before the rename notification".into())
    })
    .await;
    let closed = control.shutdown().await;
    outcome??;
    closed?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let private = Server::private().await?;
    tokio::time::timeout(Duration::from_secs(10), demonstrate(private.server())).await??;
    private.shutdown().await?;
    Ok(())
}
