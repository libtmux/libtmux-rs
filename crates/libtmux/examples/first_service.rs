//! List sessions, create one with cleanup and read its pane on Tokio.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::Server;
use libtmux::{NewSession, PaneWait};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    for session in server.sessions().await? {
        println!("existing: {}", session.name().to_string_lossy());
    }

    let request = NewSession::new("first-service").command("printf 'ready\\n'; exec cat");
    let lines = server
        .with_session(request, async |session| -> Result<_, Box<dyn Error>> {
            let pane = session
                .panes()
                .await?
                .pop()
                .ok_or("the session has no pane")?;
            let seen = pane.wait_for_text("ready", Duration::from_secs(5)).await?;
            if seen != PaneWait::Arrived {
                return Err(format!("waiting for output returned {seen:?}").into());
            }
            Ok(pane.capture().await?)
        })
        .await?;

    let first = lines.first().ok_or("the pane printed nothing")?;
    println!("pane printed: {}", first.to_string_lossy());
    server.shutdown().await?;
    Ok(())
}
