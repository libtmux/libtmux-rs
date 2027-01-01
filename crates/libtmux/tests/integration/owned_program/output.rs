//! Output that may not be all the program printed says so.

use std::time::Duration;

use libtmux::{Command, PaneProgram, PaneWait, ProgramOutputLimits, since};

use super::pane::{Failure, Other, Wrapper};
use super::{FIFTY_LINES, TestResult, lines};

/// Fills the scrollback, turns to the alternate screen when it is sent a line, and back at the next.
const TURNS_TO_ALTERNATE: &str = r#"stty -echo
i=1; while [ "$i" -le 50 ]; do echo "line-$i"; i=$((i + 1)); done
read -r go; printf '\033[?1049h'; echo covered
read -r back; printf '\033[?1049l'; exec sleep 600"#;

/// Turns the program to the alternate screen when its rows are about to be read, and then `NEXT`.
const AT_THE_ROWS: &str = r#"case " $* " in *@libtmux-program*" capture-pane "*) if [ ! -e "$0.note" ]; then
    : > "$0.note"
    pane=$(tmux list-panes -a -F '#{pane_id} #{pane_start_command}' | sed -n 's/ sh -c .*line-.*//p')
    turn() {
        tmux send-keys -t "$pane" Enter
        until [ "$(tmux display-message -p -t "$pane" '#{alternate_on}')" = "$1" ]; do sleep 0.02; done
    }
    turn 1
    NEXT
fi ;; esac"#;

macro_rules! reads_rows_and_screen_together {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // The program stays there, or it is back when the next request looks.
        for (label, next, whole) in [
            ("stays on alternate", "", false),
            (
                "returns from alternate",
                r#"tmux "$@"; status=$?; turn 0; exit "$status""#,
                true,
            ),
        ] {
            let label = format!("{} {label}", stringify!($client));
            let turn = AT_THE_ROWS.replace("NEXT", next);
            let wrapper = Wrapper::install(fixture.socket_path(), &label, &turn)?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let printer = PaneProgram::new("sh")?.args(["-c", TURNS_TO_ALTERNATE]);
            let output = owner
                .try_with_program(printer, $($async)? |program| {
                    let seen = program.pane().wait_for_text("line-50", within)$(.$wait)??;
                    assert_eq!(seen, PaneWait::Arrived);
                    Ok::<_, Failure>(program.output(ProgramOutputLimits::default())$(.$wait)??)
                })
                $(.$wait)??;
            assert!(wrapper.note().exists(), "{label}: the program stayed on its main screen");
            let read = lines(&output);
            assert_eq!(read.contains(&"line-50".to_owned()), whole, "{label}: {read:?}");
            assert_eq!(output.is_truncated(), !whole, "{label}: {read:?}");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_rows_are_read_from_the_screen_that_was_looked_at() -> TestResult {
    reads_rows_and_screen_together!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_rows_are_read_from_the_screen_that_was_looked_at() -> TestResult {
    reads_rows_and_screen_together!(tokio.await async);
    Ok(())
}

/// Another client's request for the program's pane, or none.
type Request = &'static [&'static str];

/// The `history-limit`, what the program prints, its last line, the request, the most lines to
/// keep, and whether the output is all there.
const CASES: [(u32, &str, &str, Request, u32, bool); 8] = [
    (2000, FIFTY_LINES, "line-50", &[], 100, true),
    // The window gets higher, and the scrollback shorter.
    (
        2000,
        FIFTY_LINES,
        "line-50",
        &["resize-window", "-y", "90"],
        100,
        true,
    ),
    (
        10,
        FIFTY_LINES,
        "line-50",
        &["resize-window", "-y", "90"],
        100,
        false,
    ),
    (2000, FIFTY_LINES, "line-50", &["clear-history"], 100, false),
    (
        2000,
        r"i=1; while [ $i -le 50 ]; do echo $i; i=$((i + 1)); done; printf '\033[3J'; echo cleared; exec sleep 600",
        "cleared",
        &[],
        100,
        false,
    ),
    // The window gets lower, and tmux deletes the rows below the cursor.
    (
        2000,
        r"for i in 1 2 3 4 5 6 7 8 9; do echo row-$i; done; printf '\033[3;1H'; exec sleep 600",
        "row-9",
        &["resize-window", "-y", "5"],
        100,
        false,
    ),
    // tmux drops a row at once where there is no scrollback, and the mark is the first.
    (0, "echo only; exec sleep 600", "only", &[], 100, false),
    // The lines that are kept are blank, and the one that is not has no place.
    (
        2000,
        r"echo first; yes '' | head -n 60; printf 'last\r\033[K\033]2;blank\033\\'; exec sleep 600",
        "",
        &[],
        3,
        false,
    ),
];

macro_rules! says_when_rows_are_gone {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, retry_until, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        for (limit, script, last, request, most, whole) in CASES {
            let set = Command::new("set-option").arg("-t").arg(session.id().to_string());
            let set = set.arg("history-limit").arg(limit.to_string());
            assert!(fixture.server().cmd(set)$(.$wait)??.success());
            let printer = PaneProgram::new("sh")?.args(["-c", script]);
            let output = session
                .try_with_program(printer, $($async)? |program| {
                    let pane = program.pane();
                    if last.is_empty() {
                        let titled = $($async)? || {
                            pane.refreshed()$(.$wait)?.is_ok_and(|pane| pane.title() == "blank")
                        };
                        retry_until(within, titled)$(.$wait)??;
                    } else {
                        let seen = pane.wait_for_text(last, within)$(.$wait)??;
                        assert_eq!(seen, PaneWait::Arrived);
                    }
                    if let Some((name, arguments)) = request.split_first() {
                        let target = pane.id().to_string();
                        other.run(&[&[*name, "-t", &target], arguments].concat())?;
                    }
                    let limits = ProgramOutputLimits::default().max_lines(most);
                    Ok::<_, Failure>(program.output(limits)$(.$wait)??)
                })
                $(.$wait)??;
            let case = format!("{script:?} in {limit} rows, then {request:?}");
            assert_eq!(output.is_truncated(), !whole, "{case}: {:?}", lines(&output));
            if whole {
                let expected: Vec<String> = (1..=50).map(|line| format!("line-{line}")).collect();
                assert_eq!(lines(&output), expected, "{case}");
            }
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_output_is_whole_only_when_tmux_shows_it() -> TestResult {
    says_when_rows_are_gone!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_output_is_whole_only_when_tmux_shows_it() -> TestResult {
    says_when_rows_are_gone!(tokio.await async);
    Ok(())
}

/// The window's first process prints a mark that shows the output is whole. Here it is slow.
const SLOW_TO_MARK: &str = r#"case " $* " in *"new-window "*)
    count=$#
    while [ "$count" -gt 0 ]; do
        word=$1; shift; count=$((count - 1))
        case $word in *"printf "*)
            word=$(printf '%s' "$word" | sed 's/printf /sleep 0.5; printf /')
            : > "$0.note" ;;
        esac
        set -- "$@" "$word"
    done ;;
esac"#;

macro_rules! waits_for_the_mark {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        fixture.session("owner")$(.$wait)??;
        let label = concat!(stringify!($client), " slow to mark");
        let wrapper = Wrapper::install(fixture.socket_path(), label, SLOW_TO_MARK)?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(wrapper.path())
            .build()?;
        let owner = server.sessions()$(.$wait)??.remove(0);
        let printer = PaneProgram::new("echo")?.arg("done");
        let report = owner.run_program(printer, scaled(Duration::from_secs(10)))$(.$wait)??;
        assert!(wrapper.note().exists(), "the first process was not slowed");
        assert_eq!(lines(report.output()), ["done"]);
        assert!(!report.output().is_truncated(), "the program started before the mark");

        drop(wrapper);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_program_starts_after_the_mark() -> TestResult {
    waits_for_the_mark!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_program_starts_after_the_mark() -> TestResult {
    waits_for_the_mark!(tokio.await);
    Ok(())
}
