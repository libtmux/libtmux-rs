//! Named buffers and readers use the same byte contracts in both drivers.

#![cfg(all(feature = "blocking", feature = "tokio", feature = "test-support"))]

use std::cell::Cell;
use std::io::{self, Cursor};
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use libtmux::{Error, OperationError, ReleaseSuffix, ReleaseVersion, TmuxVersion};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::oneshot;

const BUFFER: &[u8] = b"binary";
const PASTE: &str = "printf '%s-%s\\n' byte identity";
const PASTED: &[u8] = b"byte-identity";

fn native_name(version: &TmuxVersion) -> &'static [u8] {
    if version
        .release()
        .is_some_and(|release| *release < ReleaseVersion::new(3, 7, ReleaseSuffix::FINAL))
    {
        b"-clip=$FIELD-\xff"
    } else {
        "-clip=$FIELD-α".as_bytes()
    }
}

fn private_path(socket: &std::path::Path) -> PathBuf {
    socket.with_file_name("buffer-data")
}

fn payload() -> Vec<u8> {
    (0..=255).cycle().take(128 * 1024 + 17).collect()
}

struct FailsAfterPrefix(Cursor<Vec<u8>>);

impl io::Read for FailsAfterPrefix {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        match io::Read::read(&mut self.0, output)? {
            0 => Err(io::Error::other("reader diagnostic must stay private")),
            count => Ok(count),
        }
    }
}

impl AsyncRead for FailsAfterPrefix {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let count = io::Read::read(&mut *self, output.initialize_unfilled())?;
        output.advance(count);
        Poll::Ready(Ok(()))
    }
}

struct InterruptedSource<'a> {
    started: Option<oneshot::Sender<()>>,
    released: &'a Cell<bool>,
    bytes: &'a [u8],
}

impl AsyncRead for InterruptedSource<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(started) = self.started.take() {
            assert!(started.send(()).is_ok(), "the reader has a waiter");
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        if !self.released.get() {
            return Poll::Ready(Err(io::Error::other("retried in the same poll")));
        }
        Pin::new(&mut self.bytes).poll_read(context, output)
    }
}

fn assert_limit(error: Error, limit: usize) {
    assert!(
        matches!(error, Error::CoreOperation { source } if matches!(*source, OperationError::BufferInputLimit { limit: cap } if cap == limit))
    );
}

fn assert_source_failure(error: Error) {
    assert!(
        !error
            .to_string()
            .contains("reader diagnostic must stay private")
    );
    assert!(
        matches!(error, Error::CoreOperation { source } if matches!(*source, OperationError::BufferInputRead { kind: io::ErrorKind::Other }))
    );
}

#[test]
fn blocking_buffer_names_round_trip() {
    let guard = libtmux::blocking::test::TestServer::new().unwrap();
    let server = guard.server();
    let pane = guard
        .session("buffer-io")
        .unwrap()
        .panes()
        .unwrap()
        .remove(0);
    let version = server.daemon_version().unwrap();
    let sent = native_name(&version);
    server.set_buffer(Some(sent), PASTE).unwrap();
    server.set_buffer(None, "latest buffer decoy").unwrap();
    let listed = server.buffer_names().unwrap();
    let name = listed.iter().find(|name| name.as_bytes() == sent).unwrap();
    pane.paste_buffer(Some(name.as_bytes())).unwrap();
    pane.send_key_names(["Enter"]).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !pane.capture().unwrap().iter().any(|line| {
        line.as_bytes()
            .windows(PASTED.len())
            .any(|bytes| bytes == PASTED)
    }) {
        assert!(
            Instant::now() < end,
            "the named buffer did not reach the pane"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = private_path(guard.socket_path());
    server.save_buffer(Some(name.as_bytes()), &path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), PASTE.as_bytes());
    std::fs::write(&path, b"from file").unwrap();
    server.load_buffer(Some(name.as_bytes()), &path).unwrap();
    assert_eq!(
        server.buffer(name).unwrap().as_deref(),
        Some(b"from file".as_slice())
    );
    server
        .load_buffer_from(Some(name.as_bytes()), b"\0\xff".as_slice(), 2)
        .unwrap();
    assert_eq!(
        server.buffer(name).unwrap().as_deref(),
        Some(b"\0\xff".as_slice())
    );
    std::fs::remove_file(path).unwrap();
    if version.has_behavior(&libtmux::since::NAMED_BUFFER_IDENTITY) {
        server.delete_buffer(name).unwrap();
        assert!(server.buffer(name).unwrap().is_none());
    } else {
        assert!(server.delete_buffer(name).is_err());
    }

    guard.shutdown().unwrap();
}

#[test]
fn blocking_binary_input_round_trips() {
    let guard = libtmux::blocking::test::TestServer::new().unwrap();
    let server = guard.server();
    guard.session("buffer-input").unwrap();
    let bytes = payload();
    server
        .load_buffer_from(Some(BUFFER), Cursor::new(&bytes), bytes.len())
        .unwrap();
    assert_eq!(
        server.buffer(BUFFER).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    let mut too_long = Cursor::new(&bytes);
    let limit = bytes.len() - 3;
    assert_limit(
        server
            .load_buffer_from(Some(BUFFER), &mut too_long, limit)
            .unwrap_err(),
        limit,
    );
    assert_eq!(too_long.position(), u64::try_from(limit + 1).unwrap());
    assert_source_failure(
        server
            .load_buffer_from(
                Some(BUFFER),
                FailsAfterPrefix(Cursor::new(vec![42; 96 * 1024])),
                bytes.len(),
            )
            .unwrap_err(),
    );
    server
        .load_buffer_from(Some(BUFFER), io::empty(), 0)
        .unwrap();
    assert_eq!(
        server.buffer(BUFFER).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert!(matches!(
        server.load_buffer_from(Some(b""), b"x".as_slice(), 1),
        Err(Error::CommandFailed {
            command: "load-buffer",
            ..
        })
    ));
    guard.shutdown().unwrap();
}

#[tokio::test]
async fn tokio_buffer_names_round_trip() {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = guard.server();
    let pane = guard
        .session("buffer-io")
        .await
        .unwrap()
        .panes()
        .await
        .unwrap()
        .remove(0);
    let version = server.daemon_version().await.unwrap();
    let sent = native_name(&version);
    server.set_buffer(Some(sent), PASTE).await.unwrap();
    server
        .set_buffer(None, "latest buffer decoy")
        .await
        .unwrap();
    let listed = server.buffer_names().await.unwrap();
    let name = listed.iter().find(|name| name.as_bytes() == sent).unwrap();
    pane.paste_buffer(Some(name.as_bytes())).await.unwrap();
    pane.send_key_names(["Enter"]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if pane.capture().await.unwrap().iter().any(|line| {
                line.as_bytes()
                    .windows(PASTED.len())
                    .any(|bytes| bytes == PASTED)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the named buffer reached the pane");
    let path = private_path(guard.socket_path());
    server
        .save_buffer(Some(name.as_bytes()), &path)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), PASTE.as_bytes());
    std::fs::write(&path, b"from file").unwrap();
    server
        .load_buffer(Some(name.as_bytes()), &path)
        .await
        .unwrap();
    assert_eq!(
        server.buffer(name).await.unwrap().as_deref(),
        Some(b"from file".as_slice())
    );
    server
        .load_buffer_from(Some(name.as_bytes()), b"\0\xff".as_slice(), 2)
        .await
        .unwrap();
    assert_eq!(
        server.buffer(name).await.unwrap().as_deref(),
        Some(b"\0\xff".as_slice())
    );
    std::fs::remove_file(path).unwrap();
    if version.has_behavior(&libtmux::since::NAMED_BUFFER_IDENTITY) {
        server.delete_buffer(name).await.unwrap();
        assert!(server.buffer(name).await.unwrap().is_none());
    } else {
        assert!(server.delete_buffer(name).await.is_err());
    }

    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn tokio_binary_input_round_trips() {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = guard.server();
    guard.session("buffer-input").await.unwrap();
    let bytes = payload();
    server
        .load_buffer_from(Some(BUFFER), Cursor::new(&bytes), bytes.len())
        .await
        .unwrap();
    assert_eq!(
        server.buffer(BUFFER).await.unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    let mut too_long = Cursor::new(&bytes);
    let limit = bytes.len() - 3;
    assert_limit(
        server
            .load_buffer_from(Some(BUFFER), &mut too_long, limit)
            .await
            .unwrap_err(),
        limit,
    );
    assert_eq!(too_long.position(), u64::try_from(limit + 1).unwrap());
    assert_source_failure(
        server
            .load_buffer_from(
                Some(BUFFER),
                FailsAfterPrefix(Cursor::new(vec![42; 96 * 1024])),
                bytes.len(),
            )
            .await
            .unwrap_err(),
    );
    server
        .load_buffer_from(Some(BUFFER), tokio::io::empty(), 0)
        .await
        .unwrap();
    assert_eq!(
        server.buffer(BUFFER).await.unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert!(matches!(
        server.load_buffer_from(Some(b""), b"x".as_slice(), 1).await,
        Err(Error::CommandFailed {
            command: "load-buffer",
            ..
        })
    ));
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn tokio_buffer_input_yields_between_interrupted_reads() {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = guard.server();
    guard.session("interrupted-input").await.unwrap();
    let (started, waiting) = oneshot::channel();
    let released = Cell::new(false);
    let bytes = b"resumed\0\xff";
    let source = InterruptedSource {
        started: Some(started),
        released: &released,
        bytes,
    };
    let (upload, ()) = tokio::join!(
        biased;
        server.load_buffer_from(Some(BUFFER), source, bytes.len()),
        async {
            waiting.await.unwrap();
            released.set(true);
        }
    );
    upload.expect("an interrupted read yields before retrying");
    assert_eq!(
        server.buffer(BUFFER).await.unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    guard.shutdown().await.unwrap();
}
