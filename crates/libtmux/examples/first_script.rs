//! Start a private server, create a session with cleanup and read its pane, without a runtime.

use std::error::Error;
use std::time::Duration;

use libtmux::blocking::SessionOutcome;
use libtmux::{NewSession, PaneWait, Server, TmuxText};

enum PaneOutput {
    Lines(Vec<TmuxText>),
    Missing,
    NotReady(PaneWait),
}

fn main() -> Result<(), Box<dyn Error>> {
    let guard = Server::temporary()?;
    let server = guard.server();

    let request = NewSession::new("first-script").command("printf 'ready\\n'; exec cat");
    let output = match server.find_or_create_session(request)? {
        SessionOutcome::Created(receipt) => {
            let outcome = (|| -> Result<PaneOutput, libtmux::Error> {
                let Some(pane) = server.pane_by_key(receipt.pane())? else {
                    return Ok(PaneOutput::Missing);
                };
                let seen = pane.wait_for_text("ready", Duration::from_secs(5))?;
                if seen != PaneWait::Arrived {
                    return Ok(PaneOutput::NotReady(seen));
                }
                Ok(PaneOutput::Lines(pane.capture()?))
            })();
            libtmux::Error::after_cleanup(outcome, server.kill_created_session(&receipt))?
        }
        SessionOutcome::Reused(session_key) => {
            let Some(session) = server.session_by_key(&session_key)? else {
                return Err("the reused session is gone".into());
            };
            let pane = session.panes()?.pop().ok_or("the session has no pane")?;
            let seen = pane.wait_for_text("ready", Duration::from_secs(5))?;
            if seen != PaneWait::Arrived {
                return Err(format!("waiting for output returned {seen:?}").into());
            }
            PaneOutput::Lines(pane.capture()?)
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
    guard.shutdown()?;
    Ok(())
}
