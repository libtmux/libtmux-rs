//! Capability discovery follows the control connection across a socket rename.
#![cfg(all(feature = "control-mode", feature = "test-support"))]

#[cfg(feature = "blocking")]
#[test]
fn blocking_reports_the_attached_daemon_until_the_connection_closes()
-> Result<(), Box<dyn std::error::Error>> {
    use libtmux::blocking::{ErrorKind, control::ControlMode, test::TestServer};

    let fixture = TestServer::new()?;
    let session = fixture.session("capabilities")?;
    let server = fixture.server();
    let expected = server.daemon_capabilities()?.ok_or("live daemon")?;
    let connection = ControlMode::attach(server, session.id());
    let floor = &libtmux::blocking::since::CONTROL_ACQUISITION;
    if !expected.tmux_version().has_behavior(floor) {
        assert_eq!(connection.unwrap_err().minimum_version(), Some(floor));
        fixture.shutdown()?;
        return Ok(());
    }
    let (sender, events) = connection?.split();
    let routed = server.over_control_mode(&sender)?;
    let socket = fixture.socket_path();
    let moved = socket.with_extension("moved");
    std::fs::rename(socket, &moved)?;
    let ordinary = server.daemon_capabilities();
    let active = routed.daemon_capabilities();
    std::fs::rename(moved, socket)?;
    events.shutdown()?;
    let closed = routed.daemon_capabilities();
    fixture.shutdown()?;

    assert!(ordinary?.is_none());
    assert_eq!(active?, Some(expected));
    assert_eq!(closed.unwrap_err().kind(), ErrorKind::Transport);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_reports_the_attached_daemon_until_the_connection_closes()
-> Result<(), Box<dyn std::error::Error>> {
    use libtmux::tokio::{ErrorKind, control::ControlMode, test::TestServer};

    let fixture = TestServer::new().await?;
    let session = fixture.session("capabilities").await?;
    let server = fixture.server();
    let expected = server.daemon_capabilities().await?.ok_or("live daemon")?;
    let connection = ControlMode::attach(server, session.id()).await;
    let floor = &libtmux::tokio::since::CONTROL_ACQUISITION;
    if !expected.tmux_version().has_behavior(floor) {
        assert_eq!(connection.unwrap_err().minimum_version(), Some(floor));
        fixture.shutdown().await?;
        return Ok(());
    }
    let (sender, events) = connection?.split();
    let routed = server.over_control_mode(&sender).await?;
    let socket = fixture.socket_path();
    let moved = socket.with_extension("moved");
    std::fs::rename(socket, &moved)?;
    let ordinary = server.daemon_capabilities().await;
    let active = routed.daemon_capabilities().await;
    std::fs::rename(moved, socket)?;
    events.shutdown().await?;
    let closed = routed.daemon_capabilities().await;
    fixture.shutdown().await?;

    assert!(ordinary?.is_none());
    assert_eq!(active?, Some(expected));
    assert_eq!(closed.unwrap_err().kind(), ErrorKind::Transport);
    Ok(())
}
