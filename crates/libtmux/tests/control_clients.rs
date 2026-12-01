//! The facade exposes shared typed control replies and limits for both clients.

#![cfg(all(
    feature = "control-mode",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]

use libtmux::protocol::control::BlockResult;

fn check_reply(reply: &BlockResult, expected: &[u8]) {
    assert!(reply.succeeded());
    assert!(reply.number() > 0);
    assert_eq!(reply.hook_failures(), 0);
    assert_eq!(reply.blocks().len(), 1);
    assert_eq!(reply.output()[0].as_bytes(), expected);
}

#[cfg(feature = "blocking")]
#[test]
fn native_control_types_limits_and_errors_are_available_through_the_facade() {
    use libtmux::Command;
    use libtmux::blocking as client;

    let guard = client::test::TestServer::new().unwrap();
    let session = guard.session("facade-native-control").unwrap();
    if !guard
        .server()
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        let error = client::control::ControlMode::attach(guard.server(), session.id()).unwrap_err();
        assert_eq!(error.kind(), client::ErrorKind::UnsupportedVersion);
        guard.shutdown().unwrap();
        return;
    }
    let limits = client::ControlLimits::default()
        .max_line_bytes(4096)
        .max_block_bytes(4096);
    #[cfg(feature = "tokio")]
    let _: libtmux::tokio::ControlLimits = limits;
    let mode: Result<client::control::ControlMode, client::Error> =
        client::control::ControlMode::attach_with_limits(guard.server(), session.id(), limits);
    let mode = mode.unwrap();
    let answer: Result<BlockResult, client::Error> = mode.send(
        Command::new("display-message")
            .arg("-p")
            .arg("native facade"),
    );
    check_reply(&answer.unwrap(), b"native facade");
    let (sender, events) = mode.split();
    let answer: Result<BlockResult, client::Error> = sender.send(
        Command::new("display-message")
            .arg("-p")
            .arg("sender facade"),
    );
    check_reply(&answer.unwrap(), b"sender facade");
    let refusal = sender
        .send(Command::new("run-shell").arg("true"))
        .unwrap_err();
    assert_eq!(refusal.kind(), client::ErrorKind::InvalidInput);
    events.shutdown().unwrap();
    guard.shutdown().unwrap();
}

#[cfg(feature = "blocking")]
#[test]
fn a_routed_scope_refuses_foreign_anchors_and_detaches_when_the_body_unwinds() {
    use libtmux::blocking as client;

    let guard = client::test::TestServer::new().unwrap();
    let server = guard.server();
    let anchor = guard.session("build").unwrap();
    let foreign = client::Server::builder()
        .socket_path(guard.socket_path().with_extension("other"))
        .build()
        .unwrap();
    let result = foreign.with_routed_control(anchor.key(), |_| Ok::<(), ()>(()));
    assert!(matches!(
        result,
        Err(client::ScopeError::Creation(
            libtmux::Error::ServerMismatch { .. }
        ))
    ));
    if server
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<(), client::ScopeError<(), ()>> =
                server.with_routed_control(anchor.key(), |routed| {
                    assert!(
                        routed
                            .clients()
                            .unwrap()
                            .iter()
                            .any(client::Client::is_control_mode)
                    );
                    panic!("the caller abandoned its saved route")
                });
        }));
        let panic = unwound.expect_err("the attached callback must run");
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"the caller abandoned its saved route")
        );
        assert!(server.clients().unwrap().is_empty());
    }
    foreign.shutdown().unwrap();
    guard.shutdown().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_control_uses_the_same_shared_limits_and_block_result_through_the_facade() {
    use libtmux::Command;
    use libtmux::tokio as client;

    let guard = client::test::TestServer::new().await.unwrap();
    let session = guard.session("facade-tokio-control").await.unwrap();
    if !guard
        .server()
        .daemon_version()
        .await
        .unwrap()
        .managed_control_eligible(true)
    {
        let error = client::control::ControlMode::attach(guard.server(), session.id())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), client::ErrorKind::UnsupportedVersion);
        guard.shutdown().await.unwrap();
        return;
    }
    let limits = client::ControlLimits::default()
        .max_line_bytes(4096)
        .max_block_bytes(4096);
    #[cfg(feature = "blocking")]
    let _: libtmux::blocking::ControlLimits = limits;
    let mode =
        client::control::ControlMode::attach_with_limits(guard.server(), session.id(), limits)
            .await
            .unwrap();
    let answer: Result<BlockResult, client::Error> = mode
        .send(
            Command::new("display-message")
                .arg("-p")
                .arg("tokio facade"),
        )
        .await;
    check_reply(&answer.unwrap(), b"tokio facade");
    let (sender, events) = mode.split();
    let answer: Result<BlockResult, client::Error> = sender
        .send(
            Command::new("display-message")
                .arg("-p")
                .arg("sender facade"),
        )
        .await;
    check_reply(&answer.unwrap(), b"sender facade");
    let refusal = sender
        .send(Command::new("run-shell").arg("true"))
        .await
        .unwrap_err();
    assert_eq!(refusal.kind(), client::ErrorKind::InvalidInput);
    events.shutdown().await.unwrap();
    guard.shutdown().await.unwrap();
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
#[tokio::test]
async fn public_control_reply_limits_are_independent_of_ordinary_stdout_limits() {
    use libtmux::{Command, blocking, tokio as asynchronous};

    let ordinary = blocking::OutputLimits::default().max_stdout_bytes(1024);
    let limits = blocking::ControlLimits::default()
        .max_line_bytes(8192)
        .max_block_bytes(8192);
    let native = blocking::test::TestServer::builder()
        .output_limits(ordinary)
        .start()
        .unwrap();
    if !native
        .server()
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        native.shutdown().unwrap();
        return;
    }
    let session = native.session("native-reply-budget").unwrap();
    let mode =
        blocking::control::ControlMode::attach_with_limits(native.server(), session.id(), limits)
            .unwrap();
    let message = "x".repeat(2048);
    let native_reply = mode.send(Command::new("display-message").arg("-p").arg(&message));
    let native_shutdown = mode.shutdown();
    let native_socket = native.server().socket_path().to_owned();
    let native_cleanup = native.shutdown();
    assert!(!native_socket.exists());

    let guard = asynchronous::test::TestServer::builder()
        .output_limits(ordinary)
        .start()
        .await
        .unwrap();
    let session = guard.session("tokio-reply-budget").await.unwrap();
    let mode = asynchronous::control::ControlMode::attach_with_limits(
        guard.server(),
        session.id(),
        limits,
    )
    .await
    .unwrap();
    let tokio_reply = mode
        .send(Command::new("display-message").arg("-p").arg(&message))
        .await;
    mode.shutdown().await.unwrap();
    guard.shutdown().await.unwrap();
    check_reply(&tokio_reply.unwrap(), message.as_bytes());
    check_reply(
        &native_reply
            .expect("control uses its response budget rather than the ordinary stdout cap"),
        message.as_bytes(),
    );
    native_shutdown.unwrap();
    native_cleanup.unwrap();
}
