# Read pane output as it arrives

`Pane::stream_output` yields the bytes a pane writes after the reader is
attached. It needs tmux 3.7 or newer and the `control-mode` feature. The
blocking client returns an iterator and the Tokio client returns a stream.

Each program opens a session running `cat`, attaches a reader and sends
`streamed`. It counts each chunk and keeps only the last seven bytes to
recognise the eight-byte marker across chunk boundaries. If the stream ends
before the marker, the program returns an error.

Add the dependencies for your client to `Cargo.toml` and save the Rust
program as `src/main.rs`. Pass the absolute socket path of an existing
server to `cargo run`. The session scope kills the session it created.

```console
$ cargo run -- "$(tmux display-message -p '#{socket_path}')"
```

When the marker arrives, the program prints `received N bytes`. The count
includes the whole chunk containing the marker.

## Blocking

A read can block while a live pane is silent. Use the Tokio version if
you need a deadline for that wait.

<!-- stream-output-example -->

```toml
[dependencies]
libtmux = { version = "=0.2.0", default-features = false, features = ["blocking", "control-mode"] }
```

```rust,no_run
//! Read a pane's output as it arrives, through a blocking iterator.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer. Reading can block
//! while a live pane is silent.

use libtmux::{Error, NewSession, Server};

const MARKER: &[u8] = b"streamed";
const TAIL_LEN: usize = MARKER.len() - 1;

fn has_marker(tail: &mut [u8; TAIL_LEN], chunk: &[u8]) -> bool {
    for &byte in chunk {
        if byte == MARKER[TAIL_LEN] && *tail == MARKER[..TAIL_LEN] {
            return true;
        }
        tail.rotate_left(1);
        tail[TAIL_LEN - 1] = byte;
    }
    false
}

fn wait_for_marker(
    chunks: impl Iterator<Item = Result<Vec<u8>, Error>>,
) -> Result<Option<u64>, Error> {
    let mut received = 0;
    let mut tail = [0; TAIL_LEN];
    for chunk in chunks {
        let chunk = chunk?;
        received += chunk.len() as u64;
        if has_marker(&mut tail, &chunk) {
            return Ok(Some(received));
        }
    }
    Ok(None)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server.with_session(
        request,
        |session| -> Result<_, Box<dyn std::error::Error>> {
            let pane = session.panes()?.pop().ok_or("the session has no pane")?;
            let mut output = pane.stream_output()?;
            let received = pane
                .send_line("streamed")
                .and_then(|()| wait_for_marker(output.by_ref()));
            Error::after_cleanup(received, output.shutdown())?
                .ok_or_else(|| "pane output ended before the marker arrived".into())
        },
    )?;

    server.shutdown()?;
    println!("received {received} bytes");
    Ok(())
}
```

<!-- /stream-output-example -->

[Standalone blocking example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/stream_output.rs).

## Tokio

The deadline covers the whole wait for the marker. A live pane that
prints nothing times out after five seconds.

<!-- stream-output-tokio-example -->

```toml
[dependencies]
libtmux = { version = "=0.2.0", default-features = false, features = ["tokio", "control-mode"] }
tokio = { version = "1.40", features = ["macros", "rt", "time"] }
tokio-stream = "0.1.19"
```

```rust,no_run
//! Read a pane's output as it arrives, through an async stream.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::time::Duration;

use libtmux::tokio::Server;
use libtmux::{Error, NewSession};
use tokio_stream::{Stream, StreamExt as _};

const MARKER: &[u8] = b"streamed";
const TAIL_LEN: usize = MARKER.len() - 1;

fn has_marker(tail: &mut [u8; TAIL_LEN], chunk: &[u8]) -> bool {
    for &byte in chunk {
        if byte == MARKER[TAIL_LEN] && *tail == MARKER[..TAIL_LEN] {
            return true;
        }
        tail.rotate_left(1);
        tail[TAIL_LEN - 1] = byte;
    }
    false
}

enum ReadOutcome {
    Arrived(u64),
    Ended,
    TimedOut,
}

async fn wait_for_marker(
    mut chunks: impl Stream<Item = Result<Vec<u8>, Error>> + Unpin,
    within: Duration,
) -> Result<ReadOutcome, Error> {
    tokio::time::timeout(within, async {
        let mut received = 0;
        let mut tail = [0; TAIL_LEN];
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            received += chunk.len() as u64;
            if has_marker(&mut tail, &chunk) {
                return Ok(ReadOutcome::Arrived(received));
            }
            tokio::task::consume_budget().await;
        }
        Ok(ReadOutcome::Ended)
    })
    .await
    .unwrap_or(Ok(ReadOutcome::TimedOut))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server
        .with_session(
            request,
            async |session| -> Result<_, Box<dyn std::error::Error>> {
                let pane = session
                    .panes()
                    .await?
                    .pop()
                    .ok_or("the session has no pane")?;
                let mut output = pane.stream_output().await?;
                let received = match pane.send_line("streamed").await {
                    Ok(()) => wait_for_marker(&mut output, Duration::from_secs(5)).await,
                    Err(error) => Err(error),
                };
                match Error::after_cleanup(received, output.shutdown().await)? {
                    ReadOutcome::Arrived(bytes) => Ok(bytes),
                    ReadOutcome::Ended => Err("pane output ended before the marker arrived".into()),
                    ReadOutcome::TimedOut => {
                        Err("pane output timed out before the marker arrived".into())
                    }
                }
            },
        )
        .await?;

    server.shutdown().await?;
    println!("received {received} bytes");
    Ok(())
}
```

<!-- /stream-output-tokio-example -->

[Standalone Tokio example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/stream_output_tokio.rs).
