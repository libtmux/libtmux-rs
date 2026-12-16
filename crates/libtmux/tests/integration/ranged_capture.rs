//! The history extent can change after a capture's metadata probe.

#![expect(
    clippy::unwrap_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use libtmux::{Command, NewSession};

#[cfg(feature = "blocking")]
use libtmux::blocking::test::install_executable;
#[cfg(all(not(feature = "blocking"), feature = "tokio"))]
use libtmux::tokio::test::install_executable;

struct CaptureClient(PathBuf);

impl Drop for CaptureClient {
    fn drop(&mut self) {
        for extension in ["socket", "pane", "grow"] {
            let _ = std::fs::remove_file(self.0.with_extension(extension));
        }
        let _ = std::fs::remove_file(&self.0);
    }
}

fn capture_client(socket: &Path, pane: &str) -> CaptureClient {
    let executable = socket.with_file_name("capture-client");
    std::fs::write(
        executable.with_extension("socket"),
        socket.as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(executable.with_extension("pane"), pane).unwrap();
    install_executable(
        &executable,
        r#"#!/bin/sh
set -eu
native=${LIBTMUX_TEST_TMUX:-tmux}
case "$*" in
  *history_size*'capture-pane -p -t '*)
    if test -f "$0.grow"; then
      rm "$0.grow"
      socket=$(cat "$0.socket")
      pane=$(cat "$0.pane")
      "$native" -N -S "$socket" send-keys -t "$pane" Enter
      tries=0
      until "$native" -N -S "$socket" capture-pane -p -t "$pane" | grep -Fxq done; do
        tries=$((tries + 1))
        test "$tries" -lt 250
        sleep .02
      done
    fi
    ;;
esac
exec "$native" "$@"
"#,
    )
    .unwrap();
    CaptureClient(executable)
}

macro_rules! changing_range {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let request = NewSession::new("capture").size(120, 40).command(
            "stty -echo; printf 'ready\\n'; IFS= read -r line; seq 1 120; printf 'done\\n'; exec sleep 30",
        );
        let pane = fixture.session(request)$(.$wait)?.unwrap().panes()$(.$wait)?.unwrap().remove(0);
        assert_eq!(
            pane.wait_for_text("ready", Duration::from_secs(5))$(.$wait)?.unwrap(),
            libtmux::$client::PaneWait::Arrived
        );
        let client = capture_client(fixture.socket_path(), pane.id().as_ref());
        let server = libtmux::$client::Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(&client.0)
            .build().unwrap();
        let pane = server.pane_by_id(pane.id())$(.$wait)?.unwrap().unwrap();
        let range = || libtmux::$client::CaptureOptions::visible().start(-10);
        assert_eq!(pane.capture_with(range())$(.$wait)?.unwrap().len(), 40);

        let command_error_hook = Command::new("set-hook").arg("-g").arg("command-error")
            .arg("display-message -p 'command-error output' ; set-option -g @capture-error-hook ran");
        let has_command_error_hook = fixture.server().cmd(command_error_hook)$(.$wait)?.unwrap().success();
        let trigger = client.0.with_extension("grow");
        std::fs::write(&trigger, b"").unwrap();
        let failure = pane.capture_with(range())$(.$wait)?.unwrap_err();
        assert!(!trigger.exists(), "the wrapper released output after the probe");
        if has_command_error_hook {
            let marker = Command::new("show-options").arg("-gqv").arg("@capture-error-hook");
            assert_eq!(fixture.server().cmd(marker)$(.$wait)?.unwrap().stdout(), b"ran\n");
            let unset = Command::new("set-hook").arg("-gu").arg("command-error");
            assert!(fixture.server().cmd(unset)$(.$wait)?.unwrap().success());
        }
        assert!(matches!(failure, libtmux::Error::CaptureRangeChanged), "{failure:?}");
        assert!(failure.is_transient());
        let retried = pane.capture_with(range())$(.$wait)?.unwrap();
        assert_eq!(retried.len(), 50);
        assert!(retried.iter().any(|line| line.as_bytes() == b"done"));
        let hook = Command::new("set-hook").arg("-g").arg("after-capture-pane")
            .arg("if-shell -F 1 '}'");
        assert!(fixture.server().cmd(hook)$(.$wait)?.unwrap().success());
        let refused = pane.capture_with(range())$(.$wait)?.unwrap_err();
        assert!(!matches!(refused, libtmux::Error::CaptureRangeChanged));
        assert!(!refused.is_transient());
        server.shutdown()$(.$wait)?.unwrap();
        drop(client);
        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_reports_changed_scrollback_during_ranged_capture() {
    changing_range!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_reports_changed_scrollback_during_ranged_capture() {
    changing_range!(tokio.await);
}
