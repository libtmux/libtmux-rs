//! A scope reads and signals its program, and nothing another client put in the pane.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::Duration;

use libtmux::{PaneExit, PaneProgram, ProgramOutputLimits, ProgramStop, since};

use super::{TestResult, install_executable};

type Failure = Box<dyn std::error::Error>;

fn real_tmux() -> OsString {
    std::env::var_os("LIBTMUX_TEST_TMUX")
        .filter(|configured| !configured.is_empty())
        .unwrap_or_else(|| "tmux".into())
}

/// Another client of the test's server.
struct Other<'a>(&'a Path);

impl Other<'_> {
    fn run(&self, arguments: &[&str]) -> Result<String, Failure> {
        let output = Process::new(real_tmux())
            .arg("-S")
            .arg(self.0)
            .args(arguments)
            .env_remove("TMUX")
            .output()?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            return Err(format!("{arguments:?}: {reason}").into());
        }
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    }
}

/// A stand-in for tmux that runs a piece of shell before it passes a request on.
///
/// In that shell `tmux` is another client of the same server.
struct Wrapper(PathBuf);

impl Wrapper {
    fn install(socket: &Path, label: &str, before: &str) -> Result<Self, Failure> {
        let executable = socket.with_file_name(label);
        let tmux = real_tmux();
        let tmux = tmux.to_str().ok_or("the path of tmux is not text")?;
        let socket = socket.to_str().ok_or("the socket's path is not text")?;
        install_executable(
            &executable,
            &format!(
                "#!/bin/sh\ntmux() {{ '{tmux}' -S '{socket}' \"$@\"; }}\n{before}\nexec '{tmux}' \"$@\"\n"
            ),
        )?;
        Ok(Self(executable))
    }
}

impl Drop for Wrapper {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

macro_rules! refuses_a_respawned_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // One replacement has ended when it is looked at, and the other keeps running.
        for (command, status) in [(&["sh", "-c", "exit 42"][..], Some(42)), (&["sleep", "622"], None)] {
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let (pane, waited, read, stop) = session
                .try_with_program(sleeper, $($async)? |program| {
                    let pane = program.pane().id().to_string();
                    other.run(&[&["respawn-pane", "-k", "-t", &pane], command].concat())?;
                    if let Some(status) = status {
                        let theirs = program.pane().wait_for_exit(within)$(.$wait)??;
                        assert_eq!(theirs, PaneExit::Exited(status), "a pane keeps the exit it has");
                    }
                    let waited = program.wait(within)$(.$wait)?;
                    let read = program.output(ProgramOutputLimits::default())$(.$wait)?;
                    let stop = program.terminate()$(.$wait)??;
                    Ok::<_, Failure>((pane, waited, read, stop))
                })
                $(.$wait)??;
            let refused = |error: &Error| {
                error.is_object_gone()
                    && matches!(error, Error::ProgramReplaced { pane: found, .. } if *found == pane)
            };
            assert!(waited.as_ref().is_err_and(&refused), "{command:?}: {waited:?}");
            assert!(read.as_ref().is_err_and(&refused), "{command:?}: {read:?}");
            assert_eq!(stop, ProgramStop::Unidentified, "{command:?}");
        }

        // The program has the pane respawned while its exit is waited for.
        let respawn = r#""$0" -S "$1" respawn-pane -k -t "$TMUX_PANE" sh -c 'exit 42'; exec sleep 611"#;
        let handover = PaneProgram::new("sh")?
            .args(["-c", respawn])
            .arg(real_tmux())
            .arg(fixture.socket_path());
        let report = session.run_program(handover, within)$(.$wait)?;
        assert!(matches!(report, Err(Error::ProgramReplaced { .. })), "{report:?}");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_respawned_pane_is_not_the_scope_s() -> TestResult {
    refuses_a_respawned_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_respawned_pane_is_not_the_scope_s() -> TestResult {
    refuses_a_respawned_pane!(tokio.await async);
    Ok(())
}

macro_rules! refuses_a_respawn_between_the_look_and_the_read {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};
        use libtmux::$client::{Error, Server};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let late = r#"case " $* " in *" capture-pane "*)
    pane=$(tmux list-panes -a -F '#{pane_id} #{pane_start_command}' | sed -n 's/ sh -c "echo mine.*//p')
    [ -z "$pane" ] || tmux respawn-pane -k -t "$pane" sh -c 'echo theirs; exec sleep 622'
;; esac"#;
        let wrapper = Wrapper::install(
            fixture.socket_path(),
            concat!(stringify!($client), " late respawn"),
            late,
        )?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(&wrapper.0)
            .build()?;
        let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;

        for script in ["echo mine; exec sleep 611", "echo mine; exit 7"] {
            let program = PaneProgram::new("sh")?.args(["-c", script]);
            let read = owner
                .with_program(program, $($async)? |program| {
                    program.output(ProgramOutputLimits::default())$(.$wait)?
                })
                $(.$wait)?;
            assert!(matches!(read, Err(Error::ProgramReplaced { .. })), "{script}: {read:?}");
        }
        // The program's own exit was read, and a report would pair it with another's output.
        let program = PaneProgram::new("sh")?.args(["-c", "echo mine; exit 7"]);
        let report = owner.run_program(program, within)$(.$wait)?;
        assert!(matches!(report, Err(Error::ProgramReplaced { .. })), "{report:?}");

        drop(wrapper);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_pane_respawned_before_the_read_is_refused() -> TestResult {
    refuses_a_respawn_between_the_look_and_the_read!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_pane_respawned_before_the_read_is_refused() -> TestResult {
    refuses_a_respawn_between_the_look_and_the_read!(tokio.await async);
    Ok(())
}
