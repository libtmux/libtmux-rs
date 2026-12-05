//! Both native clients borrow the same typed report view.

#![cfg(all(
    feature = "blocking",
    feature = "tokio",
    feature = "plan",
    feature = "test-support"
))]

use libtmux::plan::{
    NewSession, NewWindow, Outcome, PaneSlot, Plan, PlanReport, Planner, SelectPane, SelectWindow,
    SessionSlot, Slot, SplitWindow, WindowSlot,
};
use libtmux::{CreatedPane, CreatedSession, CreatedWindow, IdParseError, ServerGeneration};

fn prefix(name: &str) -> (Plan, Slot<SessionSlot>, Slot<WindowSlot>) {
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new(name).command("exec cat"));
    plan.add(SelectWindow::new(session.window()));
    let window = plan.add(NewWindow::new(session).name("work").command("exec cat"));
    (plan, session, window)
}

fn check_prefix(
    report: PlanReport<'_>,
    session_slot: Slot<SessionSlot>,
    window_slot: Slot<WindowSlot>,
) -> Result<ServerGeneration, &'static str> {
    let session: &CreatedSession = report
        .created(session_slot)
        .ok_or("verified session receipt")?;
    let window: &CreatedWindow = report
        .created(window_slot)
        .ok_or("verified window receipt")?;
    assert_eq!(session.generation(), window.generation());
    assert_eq!(window_slot.step(), 2);
    assert_eq!(report.operations()[1].outcome(), Outcome::Complete);

    let mut foreign = Plan::new();
    let foreign = foreign.add(NewSession::new("other"));
    assert_eq!(session_slot.step(), foreign.step());
    assert!(report.created(foreign).is_none());
    assert!(report.created(session_slot.window()).is_none());
    Ok(session.generation())
}

fn check_complete(
    report: PlanReport<'_>,
    session: Slot<SessionSlot>,
    window: Slot<WindowSlot>,
    pane: Slot<PaneSlot>,
) -> Result<(), &'static str> {
    let generation = check_prefix(report, session, window)?;
    let pane: &CreatedPane = report.created(pane).ok_or("verified pane receipt")?;
    assert_eq!(pane.generation(), generation);
    Ok(())
}

fn partial(name: &str) -> Result<(Plan, Slot<SessionSlot>, Slot<WindowSlot>), IdParseError> {
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new(name).command("exec cat"));
    let absent = "%90210".parse::<libtmux::PaneId>()?;
    plan.add(SelectPane::new(absent));
    let skipped = plan.add(NewWindow::new(session).name("skipped"));
    Ok((plan, session, skipped))
}

fn check_partial(report: PlanReport<'_>, session: Slot<SessionSlot>, skipped: Slot<WindowSlot>) {
    assert!(report.created(session).is_some());
    assert_eq!(report.operations()[1].outcome(), Outcome::Failed);
    assert_eq!(report.operations()[2].outcome(), Outcome::Skipped);
    assert!(report.created(skipped).is_none());
}

#[test]
fn blocking_creation_slots_match_successful_partial_and_interrupted_runs() {
    let guard = libtmux::blocking::test::TestServer::new().unwrap();
    let server = guard.server();

    let (mut plan, session, window) = prefix("complete");
    let pane = plan.add(SplitWindow::new(window));
    let result = server.run_plan(&plan, Planner::Folding).unwrap();
    assert!(result.is_complete());
    check_complete(result.report(), session, window, pane).unwrap();
    assert!(
        server
            .inspect_session(result.report().created(session).unwrap())
            .is_ok()
    );

    let (plan, session, skipped) = partial("partial").unwrap();
    let result = server.run_plan(&plan, Planner::Sequential).unwrap();
    assert!(!result.is_complete());
    check_partial(result.report(), session, skipped);

    let (mut plan, session, window) = prefix("interrupted");
    let duplicate = plan.add(NewSession::new("interrupted").command("exec cat"));
    let error = server.run_plan(&plan, Planner::Sequential).unwrap_err();
    let report = error.plan_report().expect("completed operation reports");
    assert_eq!(report.operations().len(), 3);
    assert!(report.created(duplicate).is_none());
    check_prefix(report, session, window).unwrap();
    let receipt = report.created(session).unwrap();
    server.kill_created_session(receipt).unwrap();
    assert!(!server.has_session("interrupted").unwrap());
    guard.shutdown().unwrap();
}

#[tokio::test]
async fn tokio_creation_slots_match_successful_partial_and_interrupted_runs() {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = guard.server();

    let (mut plan, session, window) = prefix("complete");
    let pane = plan.add(SplitWindow::new(window));
    let result = server.run_plan(&plan, Planner::Folding).await.unwrap();
    assert!(result.is_complete());
    check_complete(result.report(), session, window, pane).unwrap();
    assert!(
        server
            .inspect_session(result.report().created(session).unwrap())
            .await
            .is_ok()
    );

    let (plan, session, skipped) = partial("partial").unwrap();
    let result = server.run_plan(&plan, Planner::Sequential).await.unwrap();
    assert!(!result.is_complete());
    check_partial(result.report(), session, skipped);

    let (mut plan, session, window) = prefix("interrupted");
    let duplicate = plan.add(NewSession::new("interrupted").command("exec cat"));
    let error = server
        .run_plan(&plan, Planner::Sequential)
        .await
        .unwrap_err();
    let report = error.plan_report().expect("completed operation reports");
    assert_eq!(report.operations().len(), 3);
    assert!(report.created(duplicate).is_none());
    check_prefix(report, session, window).unwrap();
    let receipt = report.created(session).unwrap();
    server.kill_created_session(receipt).await.unwrap();
    assert!(!server.has_session("interrupted").await.unwrap());
    guard.shutdown().await.unwrap();
}
