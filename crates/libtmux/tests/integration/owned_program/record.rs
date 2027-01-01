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

/// Records it once more, later in the same request.
const SPARE: &str = "#{?#{after-set-option},,#{pane_pid} #{pane_start_command} end}";

/// Names the program's process, at the end of the same request.
const REPORT: &str = "#{pane_id} #{pane_pid}";

/// Shell that puts other formats in the request that starts the program.
fn cut([record, spare, report]: [&str; 3]) -> String {
    format!(
        r#"case " $* " in *" respawn-pane "*)
    for argument; do
        shift
        case "$argument" in
            '{RECORD}') argument='{record}' ;;
            '{SPARE}') argument='{spare}' ;;
            '{REPORT}') argument='{report}' ;;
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

        for (formats, known) in [
            (["#{pane_pid} ", SPARE, REPORT], true),
            (["", SPARE, REPORT], true),
            ([RECORD, "", "#{pane_id} "], true),
            ([RECORD, "#{pane_pid} ", ""], true),
            (["#{pane_pid} ", SPARE, "#{pane_id} "], true),
            (["", SPARE, ""], true),
            // Nothing says what the scope put there.
            (["", "#{pane_pid} ", REPORT], false),
        ] {
            let label = concat!(stringify!($client), " cuts the record");
            let wrapper = Wrapper::install(fixture.socket_path(), label, &cut(formats))?;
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
                    assert_eq!(after, before, "{formats:?}");
                }
                // The pane stays, and the error says that the cleanup failed too.
                Err(ScopeError::Creation(libtmux::$client::Error::OperationAndCleanup { .. }))
                    if !known =>
                {
                    assert_eq!(after.lines().count(), before.lines().count() + 1, "{after}");
                    assert!(after.ends_with("sleep 611"), "{after}");
                    continue;
                }
                ran => return Err(format!("{formats:?}: {ran:?}").into()),
            }

            // tmux 3.8 and newer no longer name the process of a program that has ended.
            let short = PaneProgram::new("sh")?.arg("-c").arg("exit 7");
            let report = owner.run_program(short, within)$(.$wait)??;
            assert_eq!(*report.exit(), PaneExit::Exited(7), "{formats:?}");
            assert_eq!(other.run(&list)?, before, "{formats:?}");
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

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // The record is cut off, and a user's hook respawns the pane before the spare is made.
        let started = "#{==:#{pane_start_command},sleep 611}";
        let hook = format!("if-shell -F '{started}' \"respawn-pane -k 'exec sleep 622'\"");
        other.run(&["set-hook", "-g", "after-set-option", &hook])?;
        let label = concat!(stringify!($client), " cuts under a hook");
        let formats = cut(["", SPARE, REPORT]);
        let wrapper = Wrapper::install(fixture.socket_path(), label, &formats)?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(wrapper.path())
            .build()?;
        let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
        let sleeper = PaneProgram::new("sleep")?.arg("611");
        let report = owner.run_program(sleeper, within)$(.$wait)?;
        assert!(report.is_err(), "{report:?}");
        let after = other.run(&["list-panes", "-a", "-F", "#{pane_start_command}"])?;
        assert!(after.contains("sleep 622"), "another client's process: {after}");

        drop(wrapper);
        fixture.shutdown()$(.$wait)??;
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
