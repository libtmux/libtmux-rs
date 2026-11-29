//! Run an external reader against a private tmux server.

use std::process::Command;

use libtmux_blocking::test::TestServer;
use libtmux_blocking::{ServerGeneration, SessionId};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let reader = std::env::args_os()
        .nth(1)
        .ok_or("pass the reader executable")?;
    let fixture = TestServer::new()?;
    let server = fixture.server();
    let keeper = server.new_session("fixture")?;
    let generation: ServerGeneration = keeper.generation();
    let before: Vec<SessionId> = server
        .sessions()?
        .into_iter()
        .map(|session| session.id().clone())
        .collect();
    let status = Command::new(reader).arg(fixture.socket_path()).status()?;
    if !status.success() {
        return Err(format!("reader exited with {status}").into());
    }
    let after: Vec<SessionId> = server
        .sessions()?
        .into_iter()
        .map(|session| session.id().clone())
        .collect();
    if server.generation()? != generation || before != after {
        return Err("reader changed the fixture sessions".into());
    }
    fixture.shutdown()?;
    Ok(())
}
