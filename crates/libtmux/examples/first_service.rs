//! Start a private server, create a session with cleanup and read its pane on Tokio.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::{Server, SessionOutcome};
use libtmux::{NewSession, PaneWait, TmuxText};

enum PaneOutput {
    Lines(Vec<TmuxText>),
    Missing,
    NotReady(PaneWait),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let guard = Server::temporary().await?;
    let server = guard.server();

    let request = NewSession::new("first-service").command("printf 'ready\\n'; exec cat");
    let output = match server.find_or_create_session(request).await? {
        SessionOutcome::Created(receipt) => {
            let outcome = async {
                let Some(pane) = server.pane_by_key(receipt.pane()).await? else {
                    return Ok(PaneOutput::Missing);
                };
                let seen = pane.wait_for_text("ready", Duration::from_secs(5)).await?;
                if seen != PaneWait::Arrived {
                    return Ok(PaneOutput::NotReady(seen));
                }
                Ok(PaneOutput::Lines(pane.capture().await?))
            }
            .await;
            libtmux::Error::after_cleanup(outcome, server.kill_created_session(&receipt).await)?
        }
        SessionOutcome::Reused(session_key) => {
            let Some(session) = server.session_by_key(&session_key).await? else {
                return Err("the reused session is gone".into());
            };
            let pane = session
                .panes()
                .await?
                .pop()
                .ok_or("the session has no pane")?;
            let seen = pane.wait_for_text("ready", Duration::from_secs(5)).await?;
            if seen != PaneWait::Arrived {
                return Err(format!("waiting for output returned {seen:?}").into());
            }
            PaneOutput::Lines(pane.capture().await?)
        }
    };

    let lines = match output {
        PaneOutput::Lines(lines) => lines,
        PaneOutput::Missing => return Err("the pane is gone".into()),
        PaneOutput::NotReady(seen) => {
            return Err(format!("waiting for output returned {seen:?}").into());
        }
    };
    let first = lines.first().ok_or("the pane printed nothing")?;
    println!("pane printed: {}", first.to_string_lossy());
    guard.shutdown().await?;
    Ok(())
}
