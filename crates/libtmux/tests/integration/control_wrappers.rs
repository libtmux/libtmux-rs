//! Control qualification reports when a pinned script needs its original path.

use std::path::{Path, PathBuf};

#[cfg(feature = "blocking")]
use libtmux::blocking::test::install_executable;
#[cfg(all(not(feature = "blocking"), feature = "tokio"))]
use libtmux::tokio::test::install_executable;

struct Wrappers {
    _directory: tempfile::TempDir,
    relative: PathBuf,
    relative_with_version: PathBuf,
    relative_attach: PathBuf,
    absolute: PathBuf,
}

impl Wrappers {
    fn beside(socket: &Path, native: &Path) -> std::io::Result<Self> {
        let parent = socket.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        let directory = tempfile::tempdir_in(parent)?;
        let file = |name: &str| directory.path().join(name);
        let helper = file("real-tmux");
        std::os::unix::fs::symlink(native, &helper)?;
        let absolute = format!("exec '{}' \"$@\"", helper.display());
        let relative = r#"exec "$(dirname "$0")/real-tmux" "$@""#;
        let script = |name, body: &str| -> std::io::Result<PathBuf> {
            let path = file(name);
            install_executable(&path, &format!("#!/bin/sh\n{body}\n"))?;
            Ok(path)
        };
        Ok(Self {
            relative: script("relative", relative)?,
            relative_with_version: script(
                "version",
                &format!("for arg; do if [ \"$arg\" = -V ]; then {absolute}; fi; done\n{relative}"),
            )?,
            relative_attach: script(
                "attach",
                &format!(
                    "for arg; do case \"$arg\" in attach|attach-session) {relative} ;; esac; done\n{absolute}"
                ),
            )?,
            absolute: script("absolute", &absolute)?,
            _directory: directory,
        })
    }
}

macro_rules! wrapper_qualification {
    ($client:ident $(.$wait:ident)?, $failure:ident) => {{
        use libtmux::$client::{Server, control::ControlMode, test::TestServer};

        let fixture = TestServer::new()$(.$wait)??;
        let server = fixture.server();
        if server.daemon_version()$(.$wait)??.managed_control_eligible(true) {
            let keeper = fixture.session("keeper")$(.$wait)??;
            let native = server.resolved_tmux_executable().ok_or("fixture has no executable")?;
            let files = Wrappers::beside(fixture.socket_path(), &native)?;
            let open = |path: &Path| Server::builder().socket_path(fixture.socket_path())
                .tmux_executable(path).build();
            for path in [&files.relative, &files.relative_with_version, &files.relative_attach] {
                let relative = open(path)?;
                assert!(relative.session("keeper")$(.$wait)??.is_some());
                let error = ControlMode::attach(&relative, keeper.id())$(.$wait)?.err().ok_or("unexpected successful attach")?;
                let display = error.to_string();
                assert!(display.contains(path.to_str().ok_or("fixture path is not UTF-8")?), "{error:?}");
                assert!(display.contains("absolute helper path"), "{error:?}");
                if path == &files.relative {
                    assert_eq!(error.kind(), libtmux::ErrorKind::$failure, "{error:?}");
                }
                assert_eq!(error.operation_effect(), Some(libtmux::Effect::NotSubmitted));
                if let Err(closed) = relative.shutdown()$(.$wait)? {
                    assert!(closed.to_string().contains(path.to_str().ok_or("fixture path is not UTF-8")?), "{closed:?}");
                }
            }

            let absolute = open(&files.absolute)?;
            let (sender, events) =
                ControlMode::attach(&absolute, keeper.id())$(.$wait)??
                    .split();
            let routed = absolute.over_control_mode(&sender)$(.$wait)??;
            let session = routed.session("keeper")$(.$wait)??;
            assert!(session.is_some());
            events.shutdown()$(.$wait)??;
            let missing = "$4294967295".parse()?;
            let unrelated = ControlMode::attach(&absolute, &missing)$(.$wait)?.err().ok_or("unexpected successful attach")?;
            assert!(!unrelated.to_string().contains("absolute helper path"));
            absolute.shutdown()$(.$wait)??;
            drop(files);
        }
        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_control_reports_the_original_script_path() -> Result<(), Box<dyn std::error::Error>> {
    wrapper_qualification!(blocking, Decode)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_control_reports_the_original_script_path() -> Result<(), Box<dyn std::error::Error>>
{
    wrapper_qualification!(tokio.await, Transport)
}
