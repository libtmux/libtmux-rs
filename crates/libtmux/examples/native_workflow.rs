//! Start a private server, create windows, wait for pane text and run a folded plan.

use std::time::Duration;

use libtmux::blocking::{PaneWait, Server};
use libtmux::plan::{OperationValue, Plan, Planner, SendKeys, SplitWindow};
use libtmux::{CreatedPane, NewSession, NewWindow, SplitDirection, SplitPane};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::with_temporary(|server| {
        server.with_session(
            NewSession::new("native-workflow")
                .size(120, 40)
                .command("exec sleep 30"),
            |session| {
                let window = session
                    .new_window(NewWindow::new("literal#{window_id}").command("exec sleep 30"))?;
                assert_eq!(window.name().as_bytes(), b"literal#{window_id}");
                let pane = window.split(
                    SplitPane::new(SplitDirection::Right)
                        .command("printf 'typed pane ready\\n'; exec sleep 30"),
                )?;
                assert_eq!(
                    pane.wait_for_text("typed pane ready", Duration::from_secs(5))?,
                    PaneWait::Arrived
                );
                assert_eq!(
                    pane.creation_receipt().map(CreatedPane::pane),
                    Some(pane.key())
                );

                let mut plan = Plan::new();
                let planned = plan.add(
                    SplitWindow::new(window.id().clone())
                        .direction(SplitDirection::Below)
                        .focus()
                        .command("exec sleep 30"),
                );
                plan.add(SendKeys::new(planned).text("literal#{pane_id}"));
                let result = server.run_plan(&plan, Planner::Folding)?;
                assert!(result.is_complete());
                let receipt = result.operations()[0].value();
                assert!(matches!(receipt, Some(OperationValue::CreatedPane(_))));
                if let Some(OperationValue::CreatedPane(receipt)) = receipt {
                    let bytes = server.capture(receipt.pane())?;
                    assert!(!bytes.is_empty());
                    server.kill_created_pane(receipt)?;
                }
                Ok(())
            },
        )
    })?;
    println!("native workflow");
    Ok(())
}
