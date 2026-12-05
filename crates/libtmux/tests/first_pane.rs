//! Both clients can use the pane key returned by session creation.

#![cfg(all(feature = "blocking", feature = "tokio", feature = "test-support"))]

use std::time::Duration;

use libtmux::{Error, NewSession, blocking, tokio as asynchronous};

#[tokio::test]
async fn a_created_pane_key_addresses_the_same_screen_in_both_clients() {
    let fixture = blocking::test::TestServer::new().unwrap();
    let blocking = fixture.server();
    let _keeper = fixture.session("keeper").unwrap();
    let asynchronous = asynchronous::Server::builder()
        .socket_path(fixture.socket_path())
        .tmux_executable(blocking.tmux_executable())
        .build()
        .unwrap();
    let foreign = asynchronous::Server::builder()
        .socket_path(fixture.socket_path().with_extension("other"))
        .build()
        .unwrap();
    let created = blocking
        .new_session(NewSession::new("report").command("printf 'report ready'; exec cat"))
        .unwrap();
    let pane = asynchronous
        .pane_by_key(created.pane())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pane.key(), created.pane());
    assert_eq!(
        pane.wait_for_text("report ready", Duration::from_secs(5))
            .await
            .unwrap(),
        asynchronous::PaneWait::Arrived
    );
    assert_eq!(
        blocking.pane_by_key(created.pane()).unwrap().unwrap().key(),
        pane.key()
    );
    let screen = blocking.capture(created.pane()).unwrap();
    assert!(
        screen
            .windows(b"report ready".len())
            .any(|bytes| bytes == b"report ready")
    );
    assert_eq!(screen, asynchronous.capture(created.pane()).await.unwrap());
    assert!(matches!(
        foreign.pane_by_key(created.pane()).await,
        Err(Error::ServerMismatch { .. })
    ));

    blocking.kill_created_session(&created).unwrap();
    assert!(blocking.pane_by_key(created.pane()).unwrap().is_none());
    assert!(
        asynchronous
            .pane_by_key(created.pane())
            .await
            .unwrap()
            .is_none()
    );
    foreign.shutdown().await.unwrap();
    asynchronous.shutdown().await.unwrap();
    fixture.shutdown().unwrap();
}
