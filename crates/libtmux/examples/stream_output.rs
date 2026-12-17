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

#[cfg(test)]
mod tests {
    use super::*;

    fn read_chunks(mut chunks: impl Iterator<Item = Vec<u8>>) -> ReadOutcome {
        wait_for_marker(Duration::MAX, |_| {
            Ok(chunks.next().map_or(PaneRead::Finished, PaneRead::Chunk))
        })
        .unwrap()
    }

    #[test]
    fn marker_spans_chunks() {
        let chunks = [b"before stre".as_slice(), b"a", b"med after"].map(<[u8]>::to_vec);
        assert_eq!(read_chunks(chunks.into_iter()), ReadOutcome::Arrived(21));
    }

    #[test]
    fn long_output_without_a_marker_ends_at_eof() {
        let chunks = std::iter::repeat_with(|| vec![b'x'; 64 * 1024])
            .take(64)
            .chain([b"streame".to_vec()]);
        assert_eq!(read_chunks(chunks), ReadOutcome::Ended);
    }

    #[test]
    fn empty_output_ends_at_eof() {
        assert_eq!(read_chunks(std::iter::empty()), ReadOutcome::Ended);
    }

    #[test]
    fn a_silent_pane_and_an_expired_budget_both_time_out() {
        let outcome = wait_for_marker(Duration::from_secs(5), |_| Ok(PaneRead::TimedOut));
        assert_eq!(outcome.unwrap(), ReadOutcome::TimedOut);
        let expired = wait_for_marker(Duration::ZERO, |_| panic!("expired budget"));
        assert_eq!(expired.unwrap(), ReadOutcome::TimedOut);
    }
}
