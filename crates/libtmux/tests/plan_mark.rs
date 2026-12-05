//! Plan execution preserves the operator's native pane mark.

#![cfg(all(
    feature = "plan",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]
#![allow(clippy::unwrap_used)]

use libtmux::Command;
use libtmux::plan::{KillPane, NewSession, Plan, Planner, SelectPane, SendKeys, SplitWindow};

macro_rules! preserve_mark {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let server = fixture.server();
        let anchor = fixture.session(NewSession::new("anchor").command("exec cat"))$(.$wait)?.unwrap();
        let anchor = anchor.panes()$(.$wait)?.unwrap().remove(0);
        for (marked, expect_success) in [(true, true), (false, true), (true, false), (false, false)] {
            let set = Command::new("select-pane")
                .arg(if marked { "-m" } else { "-M" })
                .arg("-t")
                .arg(anchor.id().as_ref());
            assert!(server.cmd(set)$(.$wait)?.unwrap().success());
            let query = || Command::new("display-message").arg("-p").arg("-t")
                .arg(anchor.id().as_ref()).arg("#{pane_marked}|#{pane_marked_set}");
            let before = server.cmd(query())$(.$wait)?.unwrap();
            assert_eq!(before.stdout(), if marked { b"1|1\n" } else { b"0|0\n" });

            let name = format!("batch-{marked}-{expect_success}");
            let mut plan = Plan::new();
            let session = plan.add(NewSession::new(name.as_str()).size(100, 32).command("exec cat"));
            let pane = plan.add(SplitWindow::from_pane(session.pane()).command("exec cat").focus());
            plan.add(SelectPane::new(pane));
            if !expect_success {
                plan.add(KillPane::new(pane));
                plan.add(SendKeys::new(pane).text("unexpected input"));
            }
            let result = server.run_plan(&plan, Planner::Marked)$(.$wait)?.unwrap();
            assert_eq!(result.is_complete(), expect_success);
            let id = result.created(pane.step()).unwrap();
            if expect_success {
                let active = Command::new("display-message").arg("-p").arg("-t")
                    .arg(id).arg("#{pane_active}");
                assert_eq!(server.cmd(active)$(.$wait)?.unwrap().stdout(), b"1\n");
            } else {
                let id = id.to_str().unwrap().parse().unwrap();
                assert!(server.pane_by_id(&id)$(.$wait)?.unwrap().is_none());
                assert!(result.steps().last().unwrap().refusal().is_some());
            }

            let after = server.cmd(query())$(.$wait)?.unwrap();
            assert_eq!(after.stdout(), before.stdout(), "{name}");
        }
        fixture.shutdown()$(.$wait)?.unwrap();
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_plan_preserves_a_set_or_empty_mark() {
    preserve_mark!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_plan_preserves_a_set_or_empty_mark() {
    preserve_mark!(tokio.await);
}

const SPLIT_READY: &str = "mark-test-split-ready";
const CONTINUE_PLAN: &str = "mark-test-continue";

fn waiting_split_hook() -> Command {
    Command::new("set-hook")
        .arg("-g")
        .arg("after-split-window")
        .arg(format!(
            "wait-for -S {SPLIT_READY} ; wait-for {CONTINUE_PLAN}"
        ))
}

fn focused_plan() -> Plan {
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new("batch").command("exec cat"));
    let pane = plan.add(
        SplitWindow::from_pane(session.pane())
            .command("exec cat")
            .focus(),
    );
    plan.add(SelectPane::new(pane));
    plan
}

macro_rules! operator_pane {
    ($fixture:ident, $name:literal $(, $wait:ident)?) => {
        $fixture.session($name)$(.$wait)?.unwrap().panes()$(.$wait)?.unwrap().remove(0)
    };
}

fn mark_pane(pane: &libtmux::PaneId) -> Command {
    Command::new("select-pane")
        .arg("-m")
        .arg("-t")
        .arg(pane.as_ref())
}

fn observed_mark(pane: &libtmux::PaneId) -> Command {
    Command::new("display-message")
        .arg("-p")
        .arg("-t")
        .arg(pane.as_ref())
        .arg("#{pane_marked}|#{pane_marked_set}")
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_plan_preserves_a_mark_set_during_execution() {
    let fixture = libtmux::blocking::test::TestServer::new().unwrap();
    let server = fixture.server();
    let first = operator_pane!(fixture, "initial-mark");
    let later = operator_pane!(fixture, "later-mark");
    assert!(server.cmd(mark_pane(first.id())).unwrap().success());
    assert!(server.cmd(waiting_split_hook()).unwrap().success());
    let plan = focused_plan();

    std::thread::scope(|scope| {
        let run = scope.spawn(|| server.run_plan(&plan, Planner::Marked));
        let ready = server.wait_for_channel(SPLIT_READY, std::time::Duration::from_secs(5));
        assert_eq!(ready.unwrap(), libtmux::blocking::ChannelWait::Signalled);
        assert!(server.cmd(mark_pane(later.id())).unwrap().success());
        server.signal_channel(CONTINUE_PLAN).unwrap();
        assert!(run.join().unwrap().unwrap().is_complete());
    });

    assert_eq!(
        server.cmd(observed_mark(later.id())).unwrap().stdout(),
        b"1|1\n"
    );
    fixture.shutdown().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_plan_preserves_a_mark_set_during_execution() {
    let fixture = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = fixture.server();
    let first = operator_pane!(fixture, "initial-mark", await);
    let later = operator_pane!(fixture, "later-mark", await);
    assert!(server.cmd(mark_pane(first.id())).await.unwrap().success());
    assert!(server.cmd(waiting_split_hook()).await.unwrap().success());
    let plan = focused_plan();

    let operator = async {
        let ready = server.wait_for_channel(SPLIT_READY, std::time::Duration::from_secs(5));
        assert_eq!(ready.await.unwrap(), libtmux::tokio::ChannelWait::Signalled);
        assert!(server.cmd(mark_pane(later.id())).await.unwrap().success());
        server.signal_channel(CONTINUE_PLAN).await.unwrap();
    };
    let (run, ()) = tokio::join!(server.run_plan(&plan, Planner::Marked), operator);
    assert!(run.unwrap().is_complete());
    assert_eq!(
        server
            .cmd(observed_mark(later.id()))
            .await
            .unwrap()
            .stdout(),
        b"1|1\n"
    );
    fixture.shutdown().await.unwrap();
}
