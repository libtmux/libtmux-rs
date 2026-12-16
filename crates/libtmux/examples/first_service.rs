//! Start a private server, run a scoped session, wait for its output, and capture it on Tokio.
//! For stale-handle recovery see `examples/recover.rs`, and for `find_or_create_session` see `README.md`.

use std::error::Error;
use std::time::Duration;

use libtmux::NewSession;
use libtmux::tokio::{PaneWait, Server};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let lines = Server::with_temporary(async |server| {
        let request = NewSession::new("first-service").command("printf 'ready\\n'; exec cat");
        server
            .with_session(request, async |session| {
                let Some(pane) = session.panes().await?.pop() else {
                    return Ok(Vec::new());
                };
                if pane.wait_for_text("ready", Duration::from_secs(5)).await? != PaneWait::Arrived {
                    return Ok(Vec::new());
                }
                pane.capture().await
            })
            .await
    })
    .await?;

    let first = lines.first().ok_or("the pane did not print 'ready'")?;
    println!("pane printed: {}", first.display_lossy());
    Ok(())
}
