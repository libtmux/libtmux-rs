//! Control qualification reports when a pinned script needs its original path.

#![cfg(all(
    feature = "control-mode",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

#[cfg(feature = "blocking")]
use libtmux::blocking::test::install_executable;
#[cfg(all(not(feature = "blocking"), feature = "tokio"))]
use libtmux::tokio::test::install_executable;

struct Wrappers {
    helper: PathBuf,
    relative: PathBuf,
    relative_with_version: PathBuf,
    relative_attach: PathBuf,
    absolute: PathBuf,
}

impl Wrappers {
    fn beside(socket: &Path, native: &Path) -> Self {
        let wrappers = Self {
            helper: socket.with_file_name("real-tmux"),
            relative: socket.with_file_name("relative-tmux"),
            relative_with_version: socket.with_file_name("relative-version-tmux"),
            relative_attach: socket.with_file_name("relative-attach-tmux"),
            absolute: socket.with_file_name("absolute-tmux"),
        };
        std::os::unix::fs::symlink(native, &wrappers.helper).unwrap();
        install_executable(
            &wrappers.relative,
            "#!/bin/sh\nexec \"$(dirname \"$0\")/real-tmux\" \"$@\"\n",
        )
        .unwrap();
        install_executable(
            &wrappers.relative_with_version,
            &format!(
                "#!/bin/sh\nif printf \"%s\\n\" \"$@\" | grep -Fxq -- -V; then exec '{}' \"$@\"; fi\nexec \"$(dirname \"$0\")/real-tmux\" \"$@\"\n",
                wrappers.helper.display()
            ),
        )
        .unwrap();
        install_executable(
            &wrappers.relative_attach,
            &format!(
                "#!/bin/sh\nfor arg; do case \"$arg\" in attach|attach-session) exec \"$(dirname \"$0\")/real-tmux\" \"$@\" ;; esac; done\nexec '{}' \"$@\"\n",
                wrappers.helper.display()
            ),
        )
        .unwrap();
        install_executable(
            &wrappers.absolute,
            &format!("#!/bin/sh\nexec '{}' \"$@\"\n", wrappers.helper.display()),
        )
        .unwrap();
        wrappers
    }
}

impl Drop for Wrappers {
    fn drop(&mut self) {
        for path in [
            &self.absolute,
            &self.relative,
            &self.relative_with_version,
            &self.relative_attach,
            &self.helper,
        ] {
            let _ = std::fs::remove_file(path);
        }
    }
}

macro_rules! wrapper_qualification {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, control::ControlMode, test::TestServer};

        let fixture = TestServer::new()$(.$wait)?.unwrap();
        let server = fixture.server();
        if server.daemon_version()$(.$wait)?.unwrap().managed_control_eligible(true) {
            let keeper = fixture.session("keeper")$(.$wait)?.unwrap();
            let native = server.resolved_tmux_executable().unwrap();
            let files = Wrappers::beside(fixture.socket_path(), &native);
            let open = |path: &Path| Server::builder().socket_path(fixture.socket_path())
                .tmux_executable(path).build().unwrap();
            for path in [&files.relative, &files.relative_with_version, &files.relative_attach] {
                let relative = open(path);
                assert!(relative.session("keeper")$(.$wait)?.unwrap().is_some());
                let error = ControlMode::attach(&relative, keeper.id())$(.$wait)?.unwrap_err();
                let display = error.to_string();
                assert!(display.contains(path.to_str().unwrap()), "{error:?}");
                assert!(display.contains("absolute helper path"), "{error:?}");
                assert_eq!(error.operation_effect(), Some(libtmux::Effect::NotSubmitted));
                if let Err(closed) = relative.shutdown()$(.$wait)? {
                    assert!(closed.to_string().contains(path.to_str().unwrap()), "{closed:?}");
                }
            }

            let absolute = open(&files.absolute);
            let (sender, events) =
                ControlMode::attach(&absolute, keeper.id())$(.$wait)?
                    .unwrap_or_else(|error| panic!("absolute helper attach: {error:?}"))
                    .split();
            let routed = absolute.over_control_mode(&sender)$(.$wait)?
                .unwrap_or_else(|error| panic!("absolute helper route: {error:?}"));
            let session = routed.session("keeper")$(.$wait)?
                .unwrap_or_else(|error| panic!("routed keeper listing: {error:?}"));
            assert!(session.is_some());
            events.shutdown()$(.$wait)?
                .unwrap_or_else(|error| panic!("absolute helper shutdown: {error:?}"));
            let missing = "$4294967295".parse().unwrap();
            let unrelated = ControlMode::attach(&absolute, &missing)$(.$wait)?.unwrap_err();
            assert!(!unrelated.to_string().contains("absolute helper path"));
            absolute.shutdown()$(.$wait)?.unwrap();
            drop(files);
        }
        fixture.shutdown()$(.$wait)?.unwrap();
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_control_reports_the_original_script_path() {
    wrapper_qualification!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_control_reports_the_original_script_path() {
    wrapper_qualification!(tokio.await);
}
