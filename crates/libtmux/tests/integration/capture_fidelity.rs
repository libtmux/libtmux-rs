//! Capture line cardinality, joined trailing spaces, and deduplicated physical panes.

use std::collections::HashSet;
use std::time::Duration;

use libtmux::{CaptureOptions, Command, NewSession, PaneWait, TmuxText};

type TestResult = Result<(), Box<dyn std::error::Error>>;

macro_rules! check_blank_row_and_pending_empty {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let session = fixture
            .session(
                NewSession::new("blank-row")
                    .size(40, 8)
                    .command("stty -echo; printf '\\nready-after-blank\\n'; exec sleep 30"),
            )
            $(.$wait)??;
        let pane = session.panes()$(.$wait)??.remove(0);
        assert_eq!(
            pane.wait_for_text("ready-after-blank", Duration::from_secs(5))
                $(.$wait)??,
            PaneWait::Arrived,
        );

        let blank_row = pane
            .capture_with(CaptureOptions::visible().start(0).end(0))
            $(.$wait)??;
        assert_eq!(blank_row, vec![TmuxText::from("")]);

        let pending = pane
            .capture_with(CaptureOptions::visible().pending_escape())
            $(.$wait)??;
        assert!(pending.is_empty(), "quiescent pane returned {pending:?}");

        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

macro_rules! check_joined_trailing_spaces {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let session = fixture
            .session(
                NewSession::new("join-spaces")
                    .size(20, 8)
                    .command(
                        "stty -echo; printf 'trail   \\n12345678901234567890tail   \\njoined-done\\n'; exec sleep 30",
                    ),
            )
            $(.$wait)??;
        let pane = session.panes()$(.$wait)??.remove(0);
        assert_eq!(
            pane.wait_for_text("joined-done", Duration::from_secs(5))
                $(.$wait)??,
            PaneWait::Arrived,
        );

        let captured = pane
            .capture_with(CaptureOptions::visible().join_wrapped())
            $(.$wait)??;
        assert!(
            captured.len() >= 3,
            "expected at least three joined lines, got {captured:?}"
        );
        assert_eq!(captured[0], TmuxText::from("trail   "));
        assert_eq!(
            captured[1],
            TmuxText::from("12345678901234567890tail   ")
        );

        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

macro_rules! check_unique_panes {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let server = fixture.server();
        let left = fixture.session("left-unique")$(.$wait)??;
        let right = fixture.session("right-unique")$(.$wait)??;
        let shared = left
            .new_window("shared-pane-window")
            $(.$wait)??;
        shared.link_to(&right, None)$(.$wait)??;

        let all = server.panes()$(.$wait)??;
        let unique = server.unique_panes()$(.$wait)??;
        assert_eq!(server.windows()$(.$wait)??.len(), 3);
        assert_eq!(server.window_links()$(.$wait)??.len(), 4);
        assert_eq!(all.len(), 4);
        assert_eq!(unique.len(), 3);

        let mut expected_order = Vec::new();
        let mut seen = HashSet::new();
        for pane in &all {
            if seen.insert(pane.key().clone()) {
                expected_order.push(pane.key().clone());
            }
        }
        let unique_keys: Vec<_> = unique.iter().map(|pane| pane.key().clone()).collect();
        assert_eq!(unique_keys, expected_order);

        // Count writes on the shared pane without sending input to a shell.
        let shared_pane = shared.active_pane()$(.$wait)??.ok_or("missing shared pane")?;
        for (rows, marker, expected) in [
            (&all, "@per_link", b"xx\n".as_slice()),
            (&unique, "@per_pane", b"x\n".as_slice()),
        ] {
            for pane in rows {
                pane.append_option(marker, "x")$(.$wait)??;
            }
            let reply = server.cmd(
                Command::new("show-options")
                    .arg("-pv")
                    .arg("-t")
                    .arg(shared_pane.id().to_string())
                    .arg(marker),
            )$(.$wait)??;
            assert!(reply.success(), "{reply:?}");
            assert_eq!(reply.stdout(), expected, "{marker}");
        }

        shared.link_to(&right, Some(9))$(.$wait)??;
        let session_all = right.panes()$(.$wait)??;
        let session_unique = right.unique_panes()$(.$wait)??;
        assert_eq!(session_all.len(), session_unique.len() + 1);
        let mut session_expected = Vec::new();
        let mut session_seen = HashSet::new();
        for pane in &session_all {
            if session_seen.insert(pane.key().clone()) {
                session_expected.push(pane.key().clone());
            }
        }
        let session_keys: Vec<_> = session_unique
            .iter()
            .map(|pane| pane.key().clone())
            .collect();
        assert_eq!(session_keys, session_expected);

        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_single_blank_row_and_pending_empty() -> TestResult {
    check_blank_row_and_pending_empty!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_single_blank_row_and_pending_empty() -> TestResult {
    check_blank_row_and_pending_empty!(tokio.await)
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_joined_capture_preserves_trailing_spaces() -> TestResult {
    check_joined_trailing_spaces!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_joined_capture_preserves_trailing_spaces() -> TestResult {
    check_joined_trailing_spaces!(tokio.await)
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_unique_panes_deduplicates_linked_windows() -> TestResult {
    check_unique_panes!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_unique_panes_deduplicates_linked_windows() -> TestResult {
    check_unique_panes!(tokio.await)
}
