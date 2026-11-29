//! The facade exposes shared typed control replies and limits for both clients.

#![cfg(all(feature = "control-mode", feature = "test-support"))]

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
