//! Start a private server, run a scoped session, wait for its output, and capture it.
//! For stale-handle recovery see `examples/recover.rs`, and for `find_or_create_session` see `README.md`.

use std::error::Error;
use std::time::Duration;

use libtmux::{NewSession, PaneWait, Server};

fn main() -> Result<(), Box<dyn Error>> {
    let lines = Server::with_temporary(|server| {
        let request = NewSession::new("first-script").command("printf 'ready\\n'; exec cat");
        server.with_session(request, |session| {
            let Some(pane) = session.panes()?.pop() else {
                return Ok(Vec::new());
            };
            if pane.wait_for_text("ready", Duration::from_secs(5))? != PaneWait::Arrived {
                return Ok(Vec::new());
            }
            pane.capture()
        })
    })?;

    let first = lines.first().ok_or("the pane did not print 'ready'")?;
    println!("pane printed: {}", first.display_lossy());
    Ok(())
}
