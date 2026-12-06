//! Named key validation through both native pane handles.

#![cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use libtmux::{Command, NewSession};

const TIMEOUT: Duration = Duration::from_secs(5);

macro_rules! named_input {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let request = NewSession::new("keys").command(
            "stty -echo; printf 'ready\\n'; IFS= read -r line; printf 'received=<%s>\\n' \"$line\"; exec sleep 30",
        );
        let session = fixture.session(request)$(.$wait)?.unwrap();
        let pane = session.panes()$(.$wait)?.unwrap().remove(0);
        assert_eq!(pane.wait_for_text("ready", TIMEOUT)$(.$wait)?.unwrap(), libtmux::$client::PaneWait::Arrived);

        let version = fixture.server().daemon_version()$(.$wait)?.unwrap();
        let command_error = libtmux::ReleaseVersion::new(3, 5, libtmux::ReleaseSuffix::FINAL);
        for (hook, option) in [
            ("command-error", "@keys-error-hook"),
            ("after-list-keys", "@keys-list-hook"),
        ] {
            if hook == "command-error" && !version.has_behavior(&command_error) {
                continue;
            }
            let install = Command::new("set-hook").arg("-g").arg(hook)
                .arg(format!("set-option -g {option} called"));
            assert!(fixture.server().cmd(install)$(.$wait)?.unwrap().success());
        }
        if version.has_behavior(&command_error) {
            let older = libtmux::TmuxVersion::parse_output(b"tmux 3.3a\n").unwrap();
            let nonce = libtmux::protocol::CreationNonce::from_bytes([0x25; 16]);
            let (old_check, _) = Command::key_locale_probe(nonce, &older, "λ".as_ref()).unwrap();
            let skipped = fixture.server().cmd(old_check)$(.$wait)?.unwrap();
            assert!(skipped.success());
            assert!(skipped.stdout().is_empty() && skipped.stderr().is_empty());
        }
        if !version.has_behavior(&command_error) {
            let error = pane.send_key_names(["x", "[NUL]", "Enter"])$(.$wait)?.unwrap_err();
            assert_eq!(error.kind(), libtmux::$client::ErrorKind::UnsupportedVersion);
        }
        let unicode_width = libtmux::ReleaseVersion::new(3, 4, libtmux::ReleaseSuffix::FINAL);
        if !version.has_behavior(&unicode_width) {
            let modern_key = "M-🫩";
            let native_check = Command::new("list-keys").arg("-T").arg("absent-fixture-table")
                .arg("--").arg(modern_key);
            let result = fixture.server().cmd(native_check)$(.$wait)?.unwrap();
            if result.stderr().starts_with(b"invalid key: ") {
                let error = pane.send_key_names(["x", modern_key, "Enter"])$(.$wait)?.unwrap_err();
                assert!(matches!(error, libtmux::Error::InvalidKeyName { index: 1, .. }));
            }
        }
        let error = pane.send_key_names(["x", "-not-a-key", "Enter"])$(.$wait)?.unwrap_err();
        assert_eq!(error.kind(), libtmux::$client::ErrorKind::InvalidInput);
        for marker in ["None", "Any"] {
            let error = pane.send_key_names([marker])$(.$wait)?.unwrap_err();
            assert_eq!(error.kind(), libtmux::$client::ErrorKind::InvalidInput);
        }
        pane.send_key_names(["λ", "Enter"])$(.$wait)?.unwrap();
        assert_eq!(
            pane.wait_for_text("received=<λ>", TIMEOUT)$(.$wait)?.unwrap(),
            libtmux::$client::PaneWait::Arrived
        );
        for option in ["@keys-error-hook", "@keys-list-hook"] {
            let query = Command::new("show-options").arg("-gqv").arg(option);
            let result = fixture.server().cmd(query)$(.$wait)?.unwrap();
            assert!(result.success());
            assert!(result.stdout().is_empty(), "{option} ran");
        }
        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_refuses_the_entire_mixed_named_key_sequence() {
    named_input!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_refuses_the_entire_mixed_named_key_sequence() {
    named_input!(tokio.await);
}

#[cfg(all(feature = "tokio", feature = "control-mode"))]
#[tokio::test]
async fn routed_input_validates_bound_and_unbound_keys() {
    use libtmux::tokio::{PaneWait, control::ControlMode, test::TestServer};

    let fixture = TestServer::new().await.unwrap();
    let server = fixture.server();
    if server
        .daemon_version()
        .await
        .unwrap()
        .managed_control_eligible(true)
    {
        let request = NewSession::new("control-keys").command(
            "stty -echo; printf 'ready\\n'; IFS= read -r line; printf 'received=<%s>\\n' \"$line\"; exec sleep 30",
        );
        let session = fixture.session(request).await.unwrap();
        let (sender, events) = ControlMode::attach(server, session.id())
            .await
            .unwrap()
            .split();
        let routed = server.over_control_mode(&sender).await.unwrap();
        let pane = routed
            .session("control-keys")
            .await
            .unwrap()
            .unwrap()
            .panes()
            .await
            .unwrap()
            .remove(0);
        assert_eq!(
            pane.wait_for_text("ready", TIMEOUT).await.unwrap(),
            PaneWait::Arrived
        );
        let error = pane
            .send_key_names(["x", "wrong-key-name", "Enter"])
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            libtmux::Error::InvalidKeyName { index: 1, .. }
        ));
        pane.send_key_names(["λ", "Enter"]).await.unwrap();
        assert_eq!(
            pane.wait_for_text("received=<λ>", TIMEOUT).await.unwrap(),
            PaneWait::Arrived
        );
        events.shutdown().await.unwrap();
    }
    fixture.shutdown().await.unwrap();
}
