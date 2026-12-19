# Read pane output as it arrives

`Pane::stream_output` yields the bytes a pane writes after the reader is
attached. It needs tmux 3.7 or newer and the `control-mode` feature. The
blocking client returns an iterator and the Tokio client returns a stream.

The end of the stream tells you that the reader has stopped. To learn
how the process ended, set `remain-on-exit` before it finishes and call
`Pane::wait_for_exit`. That wait reads tmux's retained status or signal
independently of the bytes the stream delivered.

Each program opens a session running `cat`, attaches a reader and sends
`streamed`. It counts each chunk and keeps only the last seven bytes to
recognise the eight-byte marker across chunk boundaries. If the stream ends
before the marker, the program returns an error.

Add the dependencies for your client to `Cargo.toml` and save the Rust
program as `src/main.rs`. Each program starts its own temporary server, runs
against a session inside it, and stops the server when done.

```console
$ cargo run
```

When the marker arrives, the program prints `received N bytes`. The count
includes the whole chunk containing the marker.

## Blocking

`next_chunk_timeout` checks buffered bytes first. Pass `Duration::ZERO`
to return without waiting for new output. A timeout leaves the stream
open, so you can refresh a display and read again.

This example gives the whole marker five seconds. Each read gets the
time left from that budget. A pane writing unrelated text cannot restart
the wait.

<!-- stream-output-example -->

```toml
[dependencies]
libtmux = { version = "0.4.8", default-features = false, features = ["blocking", "control-mode"] }
```

```rust,no_run
//! Wait up to five seconds for a marker in a pane's output.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::time::{Duration, Instant};

use libtmux::blocking::control::PaneRead;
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

#[derive(Debug, Eq, PartialEq)]
enum ReadOutcome {
    Arrived(u64),
    Ended,
    TimedOut,
}

fn wait_for_marker(
    within: Duration,
    mut read: impl FnMut(Duration) -> Result<PaneRead, Error>,
) -> Result<ReadOutcome, Error> {
    let start = Instant::now();
    let mut received = 0;
    let mut tail = [0; TAIL_LEN];
    loop {
        let remaining = within.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(ReadOutcome::TimedOut);
        }
        match read(remaining)? {
            PaneRead::Chunk(bytes) => {
                received += bytes.len() as u64;
                if has_marker(&mut tail, &bytes) {
                    return Ok(ReadOutcome::Arrived(received));
                }
            }
            PaneRead::TimedOut => return Ok(ReadOutcome::TimedOut),
            PaneRead::Finished => return Ok(ReadOutcome::Ended),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let request = NewSession::new("stream-output").command("exec cat");
    let received = Server::try_with_temporary(|server| -> Result<_, Box<dyn std::error::Error>> {
        let received = server.try_with_session(
            request,
            |session| -> Result<_, Box<dyn std::error::Error>> {
                let pane = session.panes()?.pop().ok_or("the session has no pane")?;
                let mut output = pane.stream_output()?;
                let received = pane.send_line("streamed").and_then(|()| {
                    wait_for_marker(Duration::from_secs(5), |remaining| {
                        output.next_chunk_timeout(remaining)
                    })
                });
                match Error::after_cleanup(received, output.shutdown())? {
                    ReadOutcome::Arrived(bytes) => Ok(bytes),
                    ReadOutcome::Ended => Err("pane output ended before the marker arrived".into()),
                    ReadOutcome::TimedOut => {
                        Err("marker did not arrive within five seconds".into())
                    }
                }
            },
        )?;
        Ok(received)
    })?;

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
libtmux = { version = "0.4.8", default-features = false, features = ["tokio", "control-mode"] }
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
    let request = NewSession::new("stream-output").command("exec cat");
    let received =
        Server::try_with_temporary(async |server| -> Result<_, Box<dyn std::error::Error>> {
            let received = server
                .try_with_session(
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
                            ReadOutcome::Ended => {
                                Err("pane output ended before the marker arrived".into())
                            }
                            ReadOutcome::TimedOut => {
                                Err("pane output timed out before the marker arrived".into())
                            }
                        }
                    },
                )
                .await?;
            Ok(received)
        })
        .await?;

    println!("received {received} bytes");
    Ok(())
}
```

<!-- /stream-output-tokio-example -->

[Standalone Tokio example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/stream_output_tokio.rs).
