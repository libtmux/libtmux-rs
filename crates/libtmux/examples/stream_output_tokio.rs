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

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn marker_spans_chunks() {
        let chunks =
            [b"before stre".as_slice(), b"a", b"med after"].map(|bytes| Ok(bytes.to_vec()));
        let outcome = wait_for_marker(tokio_stream::iter(chunks), TEST_TIMEOUT)
            .await
            .unwrap();
        assert!(matches!(outcome, ReadOutcome::Arrived(21)));
    }

    #[tokio::test]
    async fn long_output_without_a_marker_ends_at_eof() {
        let chunks = std::iter::repeat_with(|| Ok(vec![b'x'; 64 * 1024]))
            .take(64)
            .chain([Ok(b"streame".to_vec())]);
        let outcome = wait_for_marker(tokio_stream::iter(chunks), TEST_TIMEOUT)
            .await
            .unwrap();
        assert!(matches!(outcome, ReadOutcome::Ended));
    }

    #[tokio::test]
    async fn empty_output_ends_at_eof() {
        let outcome = wait_for_marker(tokio_stream::empty(), TEST_TIMEOUT)
            .await
            .unwrap();
        assert!(matches!(outcome, ReadOutcome::Ended));
    }

    #[tokio::test]
    async fn the_deadline_applies_to_a_silent_stream() {
        let outcome = tokio::time::timeout(
            TEST_TIMEOUT,
            wait_for_marker(tokio_stream::pending(), Duration::from_millis(1)),
        )
        .await
        .expect("the wait applies its own deadline")
        .unwrap();
        assert!(matches!(outcome, ReadOutcome::TimedOut));
    }
}
