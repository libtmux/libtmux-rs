//! A scope keeps its program when tmux cuts off what was recorded of it as it started.
//!
//! tmux 3.7 and newer give up on a format 100 ms after they began it and go on with the part
//! they have. A stand-in for tmux cuts off the format instead, so every release shows it.

use std::time::Duration;

use libtmux::{PaneExit, PaneProgram, ProgramStop, since};

use super::pane::{Failure, Other, Wrapper};
use super::{TestResult, is_sigterm};

/// Records the program in its pane, in the request that starts it.
const RECORD: &str = "#{pane_pid} #{pane_start_command} end";

/// Names the program's process, later in the same request.
const REPORT: &str = "#{pane_id} #{pane_pid}";

/// Names it once more.
const AGAIN: &str = "#{?#{after-list-panes},,#{pane_id} #{pane_pid}}";

/// Shell that puts other formats in the request that starts the program.
fn cut(record: &str, report: &str, again: &str) -> String {
    format!(
        r#"case " $* " in *" respawn-pane "*)
    for argument; do
        shift
        case "$argument" in
            '{RECORD}') argument='{record}' ;;
            '{REPORT}') argument='{report}' ;;
            '{AGAIN}') argument='{again}' ;;
        esac
        set -- "$@" "$argument"
    done
;; esac"#
    )
}

macro_rules! keeps_its_program {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};
        use libtmux::$client::{ScopeError, Server};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let list = ["list-panes", "-a", "-F", "#{pane_id} #{pane_start_command}"];
        let before = other.run(&list)?;

        for (record, report, again, known) in [
            ("#{pane_pid} ", REPORT, "", true),
            ("", REPORT, "", true),
            (RECORD, "#{pane_id} ", "", true),
            (RECORD, "", "", true),
            ("#{pane_pid} ", "#{pane_id} ", AGAIN, true),
            ("", "", AGAIN, true),
            // Nothing says which process is the program's.
            ("#{pane_pid} ", "#{pane_id} ", "", false),
        ] {
            let label = concat!(stringify!($client), " cuts the record");
            let wrapper = Wrapper::install(fixture.socket_path(), label, &cut(record, report, again))?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let ran = owner
                .try_with_program(sleeper, $($async)? |program| {
                    let stop = program.terminate()$(.$wait)??;
                    Ok::<_, Failure>((stop, program.wait(within)$(.$wait)??))
                })
                $(.$wait)?;
            let after = other.run(&list)?;
            match ran {
                Ok((ProgramStop::Requested, PaneExit::Signalled(signal))) if known => {
                    assert!(is_sigterm(&signal), "{signal:?}");
                    assert_eq!(after, before, "{record:?}, {report:?}, {again:?}");
                }
                // The pane stays, and the error says that the cleanup failed too.
                Err(ScopeError::Creation(libtmux::$client::Error::OperationAndCleanup { .. }))
                    if !known =>
                {
                    assert_eq!(after.lines().count(), before.lines().count() + 1, "{after}");
                    assert!(after.ends_with("sleep 611"), "{after}");
                }
                ran => return Err(format!("{record:?}, {report:?}, {again:?}: {ran:?}").into()),
            }
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_cut_off_record_does_not_lose_the_program() -> TestResult {
    keeps_its_program!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_cut_off_record_does_not_lose_the_program() -> TestResult {
    keeps_its_program!(tokio.await async);
    Ok(())
}

macro_rules! spares_what_a_hook_put_there {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        // The record is cut off, and a user's hook respawns the pane before the report that is left.
        for (hook, report) in [("after-set-option", REPORT), ("after-list-panes", "")] {
            let fixture = TestServer::new()$(.$wait)??;
            needs_the_program_run!(fixture $(, .$wait)?);
            let other = Other(fixture.socket_path());
            let session = fixture.session("owner")$(.$wait)??;
            let within = scaled(Duration::from_secs(10));

            let started = "#{==:#{pane_start_command},sleep 611}";
            let respawn = format!("if-shell -F '{started}' \"respawn-pane -k 'exec sleep 622'\"");
            other.run(&["set-hook", "-g", hook, &respawn])?;
            let label = concat!(stringify!($client), " cuts under a hook");
            let wrapper = Wrapper::install(fixture.socket_path(), label, &cut("", report, AGAIN))?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let ran = owner.run_program(sleeper, within)$(.$wait)?;
            assert!(ran.is_err(), "{hook}: {ran:?}");
            let after = other.run(&["list-panes", "-a", "-F", "#{pane_start_command}"])?;
            assert!(after.contains("sleep 622"), "{hook}: another client's process: {after}");

            drop(wrapper);
            fixture.shutdown()$(.$wait)??;
        }
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_cut_off_record_does_not_claim_what_a_hook_started() -> TestResult {
    spares_what_a_hook_put_there!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_cut_off_record_does_not_claim_what_a_hook_started() -> TestResult {
    spares_what_a_hook_put_there!(tokio.await);
    Ok(())
}
