//! Named paste buffers keep their exact byte identity in both drivers.

#![cfg(all(feature = "blocking", feature = "tokio", feature = "test-support"))]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use libtmux::{ReleaseSuffix, ReleaseVersion, TmuxVersion};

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
    std::fs::remove_file(path).unwrap();
    if version.has_behavior(&libtmux::since::NAMED_BUFFER_IDENTITY) {
        server.delete_buffer(name).unwrap();
        assert!(server.buffer(name).unwrap().is_none());
    } else {
        assert!(server.delete_buffer(name).is_err());
    }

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
    std::fs::remove_file(path).unwrap();
    if version.has_behavior(&libtmux::since::NAMED_BUFFER_IDENTITY) {
        server.delete_buffer(name).await.unwrap();
        assert!(server.buffer(name).await.unwrap().is_none());
    } else {
        assert!(server.delete_buffer(name).await.is_err());
    }

    guard.shutdown().await.unwrap();
}
