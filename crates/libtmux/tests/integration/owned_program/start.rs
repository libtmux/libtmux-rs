//! A start takes no pane for its own because a line of tmux's reply names it.
//!
//! A user's hook can print what tmux prints for a new window, and name any pane in it. tmux 3.7
//! and newer can cut off the line that the start asked for.

use std::time::Duration;

use libtmux::{PaneExit, PaneProgram, ProgramStop, since};

use super::pane::{AT_THE_RESPAWN, Failure, Other, Wrapper};
use super::{TestResult, is_sigterm};

/// What a pane holds and what was set on it.
fn state(other: &Other<'_>, pane: &str) -> Result<String, Failure> {
    let row = "#{pane_id} #{pane_pid} #{pane_dead} #{pane_pipe} #{pane_start_command}";
    let holds = other.run(&["display-message", "-p", "-t", pane, row])?;
    Ok(holds + "\n" + &other.run(&["show-options", "-p", "-t", pane])?)
}

macro_rules! claims_no_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let ended = fixture.session("ended")$(.$wait)??;
        other.run(&["kill-session", "-t", "=ended"])?;
        let user = other.make(&["new-window", "-t", "=owner:"])?;
        let within = scaled(Duration::from_secs(10));
        let sleeper = PaneProgram::new("sleep")?.arg("611");

        let (stop, exit) = session
            .try_with_program(sleeper.clone(), $($async)? |program| {
                let running = program.pane().id().to_string();
                for named in [&user, &running] {
                    let before = (other.run(&["list-panes", "-a"])?, state(&other, named)?);

                    // tmux refuses the window, and the only line comes from a user's hook. With
                    // one more command in the hook the client does not even exit with 1.
                    for more in ["", " ; run-shell true"] {
                        let print =
                            format!("display-message -p -t {named} '#{{E:hook_flag_F}}'{more}");
                        other.run(&["set-hook", "-g", "command-error", &print])?;
                        let refused = ended.run_program(sleeper.clone(), within)$(.$wait)?;
                        other.run(&["set-hook", "-gu", "command-error"])?;
                        let error = refused.expect_err("the session has ended");
                        let shown = format!("{error} {error:?}");
                        assert!(shown.contains("UnconfirmedCreation"), "no line read: {shown}");
                        assert!(!shown.contains(&format!("\"{named}\"")), "{shown}");
                        assert!(error.created_window().is_none(), "{shown}");
                        let after = (other.run(&["list-panes", "-a"])?, state(&other, named)?);
                        assert_eq!(after, before, "{shown}");
                    }

                    // tmux makes the window, and its own line is cut off.
                    let copied = format!("tmux display-message -p -t {named} \"$argument\";");
                    for print in [copied.as_str(), ""] {
                        let cut = format!(
                            r#"case " $* " in *" new-window "*)
    for argument; do
        shift
        case "$argument" in libtmux-create:*) {print} argument='#{{pid}}' ;; esac
        set -- "$@" "$argument"
    done
;; esac"#
                        );
                        let label = concat!(stringify!($client), " cuts the reply");
                        let wrapper = Wrapper::install(fixture.socket_path(), label, &cut)?;
                        let server = Server::builder()
                            .socket_path(fixture.socket_path())
                            .tmux_executable(wrapper.path())
                            .build()?;
                        let owner = server.session_by_id(session.id())$(.$wait)??;
                        let owner = owner.ok_or("no session")?;
                        let ran = owner.run_program(sleeper.clone(), within)$(.$wait)?;
                        let error = ran.expect_err("the reply names no pane of the start's");
                        assert!(error.created_window().is_none(), "{error:?}");
                        let after = (other.run(&["list-panes", "-a"])?, state(&other, named)?);
                        assert_eq!(after, before, "{print:?}: {error:?}");
                    }
                }
                Ok::<_, Failure>((program.terminate()$(.$wait)??, program.wait(within)$(.$wait)??))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Requested);
        assert!(matches!(&exit, PaneExit::Signalled(signal) if is_sigterm(signal)), "{exit:?}");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_start_claims_no_pane_that_a_hook_names() -> TestResult {
    claims_no_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_start_claims_no_pane_that_a_hook_names() -> TestResult {
    claims_no_pane!(tokio.await async);
    Ok(())
}

macro_rules! checks_as_it_starts {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let list = ["list-panes", "-a", "-F", "#{pane_id} #{pane_pid} #{pane_start_command}"];
        let before = other.run(&list)?;

        // Another client is faster, or tmux gives up on the check once.
        let replace = r#"tmux respawn-pane -k -t "$pane" sleep 622
    tmux display-message -p -t "$pane" '#{pane_id} #{pane_pid} #{pane_start_command}' > "$0.note""#;
        let give_up = r#"if [ ! -e "$0.note" ]; then
        : > "$0.note"
        for argument; do
            shift
            case "$argument" in '#{&&:#{==:#{pane_id},'*) argument='' ;; esac
            set -- "$@" "$argument"
        done
    fi"#;
        for (action, starts) in [(give_up, true), (replace, false)] {
            let wrapper = Wrapper::install(
                fixture.socket_path(),
                concat!(stringify!($client), " before the respawn"),
                &AT_THE_RESPAWN.replace("ACTION", action),
            )?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let program = PaneProgram::new("sh")?.arg("-c").arg("exit 7");
            let report = owner.run_program(program, within)$(.$wait)?;
            let note = std::fs::read_to_string(wrapper.note())?;
            if starts {
                assert_eq!(*report?.exit(), PaneExit::Exited(7));
                assert_eq!(other.run(&list)?, before);
            } else {
                assert!(report.is_err(), "{report:?}");
                let after = other.run(&list)?;
                assert!(note.trim().ends_with("sleep 622"), "{note}");
                assert!(after.contains(note.trim()), "another client's process: {after}");
            }
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_start_replaces_only_its_own_placeholder() -> TestResult {
    checks_as_it_starts!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_start_replaces_only_its_own_placeholder() -> TestResult {
    checks_as_it_starts!(tokio.await);
    Ok(())
}
