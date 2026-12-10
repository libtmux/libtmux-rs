//! Read a pane's output as it arrives, through a blocking iterator.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::error::Error;

use libtmux::{NewSession, Server};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server.with_session(request, |session| -> Result<_, Box<dyn Error>> {
        let pane = session.panes()?.pop().ok_or("the session has no pane")?;
        let mut output = pane.stream_output()?;
        pane.send_line("streamed")?;
        let mut received = Vec::new();
        for chunk in output.by_ref() {
            received.extend_from_slice(&chunk?);
            if received.windows(8).any(|window| window == b"streamed") {
                break;
            }
        }
        output.shutdown()?;
        Ok(received)
    })?;

    println!("received {} bytes", received.len());
    server.shutdown()?;
    Ok(())
}
