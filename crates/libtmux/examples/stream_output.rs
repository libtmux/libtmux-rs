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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_spans_chunks() {
        let chunks =
            [b"before stre".as_slice(), b"a", b"med after"].map(|bytes| Ok(bytes.to_vec()));
        assert_eq!(wait_for_marker(chunks.into_iter()).unwrap(), Some(21));
    }

    #[test]
    fn long_output_without_a_marker_ends_at_eof() {
        let chunks = std::iter::repeat_with(|| Ok(vec![b'x'; 64 * 1024]))
            .take(64)
            .chain([Ok(b"streame".to_vec())]);
        assert_eq!(wait_for_marker(chunks).unwrap(), None);
    }

    #[test]
    fn empty_output_ends_at_eof() {
        assert_eq!(wait_for_marker(std::iter::empty()).unwrap(), None);
    }
}
