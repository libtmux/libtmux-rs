//! Read a pane's output as it arrives, through an async stream.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::error::Error;

use libtmux::NewSession;
use libtmux::tokio::Server;
use tokio_stream::StreamExt as _;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server
        .with_session(request, async |session| -> Result<_, Box<dyn Error>> {
            let pane = session
                .panes()
                .await?
                .pop()
                .ok_or("the session has no pane")?;
            let mut output = pane.stream_output().await?;
            pane.send_line("streamed").await?;
            let mut received = Vec::new();
            while let Some(chunk) = output.next().await {
                received.extend_from_slice(&chunk?);
                if received.windows(8).any(|window| window == b"streamed") {
                    break;
                }
            }
            output.shutdown().await?;
            Ok(received)
        })
        .await?;

    println!("received {} bytes", received.len());
    server.shutdown().await?;
    Ok(())
}
