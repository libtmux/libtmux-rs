//! Output that may not be all the program printed says so.

use std::time::Duration;

use libtmux::{PaneProgram, PaneWait, ProgramOutputLimits, since};

use super::pane::{Failure, Wrapper};
use super::{TestResult, lines};

/// Fills the scrollback, and turns to the alternate screen when it is sent a line.
const TURNS_TO_ALTERNATE: &str = r#"i=1; while [ "$i" -le 50 ]; do echo "line-$i"; i=$((i + 1)); done
read -r go; printf '\033[?1049h'; echo covered; exec sleep 600"#;

macro_rules! reads_rows_and_screen_together {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // The program turns to the alternate screen after the look and before the rows are read.
        let turn = r#"case " $* " in *@libtmux-program*" capture-pane "*) if [ ! -e "$0.note" ]; then
    : > "$0.note"
    pane=$(tmux list-panes -a -F '#{pane_id} #{pane_start_command}' | sed -n 's/ sh -c .*line-.*//p')
    tmux send-keys -t "$pane" Enter
    while [ "$(tmux display-message -p -t "$pane" '#{alternate_on}')" = 0 ]; do sleep 0.02; done
fi ;; esac"#;
        let label = concat!(stringify!($client), " turns to alternate");
        let wrapper = Wrapper::install(fixture.socket_path(), label, turn)?;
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
        assert!(wrapper.note().exists(), "the program stayed on its main screen");
        assert!(!lines(&output).contains(&"line-50".to_owned()), "{:?}", lines(&output));
        assert!(output.is_truncated(), "the main screen is hidden, and the output reads as whole");

        drop(wrapper);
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
