---
port: rs
route: guides/batching-commands
title: Batch commands with a plan
description: Record Rust operations, compare planners, inspect outcomes, and retain ownership of partial changes.
sidebar:
  label: Batching commands
  group: Guides
  order: 7
tableOfContents: true
---

Use a [`Plan`](../../reference/libtmux_core-plan-plan/) when you know the operations before
you run them. Recording a plan does not contact tmux. You can inspect its steps,
validate its dependencies, then select a planner for execution.

This program creates a window and sends two lines to its pane. It repeats that
work with both planners, verifies the captured lines, and then checks that a
refused command stops a later operation. Each run uses a different window name
on the same private server.

## Setup and run

Use an empty directory with rustup, the 1.97.1 toolchain installed, tmux
3.3a or newer, and a Unix environment. Cargo installs `libtmux` 0.4.8 from
crates.io. The program creates a private socket in a temporary directory,
starts `cat` in its panes, and stops only the server it created. No existing
session, socket, or environment variable is required.

Save this file as `Cargo.toml`:

```toml title="Cargo.toml"
[package]
name = "libtmux-batching-example"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
tempfile = "=3.27.0"
tokio = { version = "=1.53.1", features = ["macros", "rt", "time"] }

[dependencies.libtmux]
version = "=0.4.8"
default-features = false
features = ["tokio", "plan"]

[[bin]]
name = "batching"
path = "batching.rs"
```

Only the Tokio client and the [`plan`][plan-feature] feature are enabled.
[`control-mode`][control-mode-feature] is unnecessary for these subprocess
plans, and the program uses ordinary `Server` construction rather than a
testing fixture.

Save the complete program as `batching.rs`:

```rust title="batching.rs"
use std::error::Error;
use std::time::Duration;

use libtmux::tokio::plan::{
    KillPane, NewWindow, Outcome, Plan, Planner, SendKeys,
};
use libtmux::tokio::{NewSession, Server};

type ExampleError = Box<dyn Error>;

fn check(condition: bool, message: &str) -> Result<(), ExampleError> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    let session = server
        .new_session_handle(NewSession::new("work").command("cat"))
        .await?;

    for (name, planner, expected) in [
        ("sequential", Planner::Sequential, 3),
        ("folding", Planner::Folding, 2),
    ] {
        let mut plan = Plan::new();
        let window = plan.add(
            NewWindow::new(session.id().clone())
                .name(name)
                .command("cat"),
        );
        plan.add(SendKeys::new(window.pane()).text("one").enter());
        plan.add(SendKeys::new(window.pane()).text("two").enter());
        plan.validate()?;

        let result = server.run_plan(&plan, planner).await?;
        if !result.is_complete() {
            return Err(format!("{name} did not complete: {:?}", result.operations()).into());
        }
        check(result.dispatches() == expected, "unexpected dispatch count")?;

        let windows = session.windows().await?;
        let created = windows
            .iter()
            .find(|window| window.name().as_bytes() == name.as_bytes())
            .ok_or("created window is missing")?;
        let panes = created.panes().await?;
        let pane = panes.first().ok_or("created window has no pane")?;
        loop {
            let lines = pane.capture().await?;
            if lines.iter().any(|line| line.as_bytes() == b"one")
                && lines.iter().any(|line| line.as_bytes() == b"two")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!("{name}: {} dispatches; one, two", result.dispatches());
    }

    // tmux refuses input for the pane that the second operation kills.
    let mut refused = Plan::new();
    let doomed =
        refused.add(NewWindow::new(session.id().clone()).command("cat"));
    refused.add(KillPane::new(doomed.pane()));
    refused.add(SendKeys::new(doomed.pane()).text("gone").enter());
    refused.add(NewWindow::new(session.id().clone()).name("must-not-exist"));
    let result = server.run_plan(&refused, Planner::Sequential).await?;
    check(
        !result.is_complete(),
        "tmux should refuse input for a killed pane",
    )?;
    let outcomes: Vec<_> = result
        .operations()
        .iter()
        .map(|operation| operation.outcome())
        .collect();
    check(
        outcomes
            == [
                Outcome::Complete,
                Outcome::Complete,
                Outcome::Failed,
                Outcome::Skipped,
            ],
        "the failed and skipped operations were not distinguished",
    )?;
    check(
        session
            .windows()
            .await?
            .iter()
            .all(|window| window.name().as_bytes() != b"must-not-exist"),
        "the operation after the failure ran",
    )?;
    println!("refused plan: failed, skipped");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let directory = tempfile::Builder::new()
        .prefix("docs-batching-")
        .tempdir()?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    let outcome = tokio::time::timeout(Duration::from_secs(10), demonstrate(&server)).await;

    // Stop the tmux server this program started, then release the client.
    let killed = server.kill().await;
    let closed = server.shutdown().await;
    let cleanup_failed = killed.is_err() || closed.is_err();
    let mut failures = Vec::new();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(format!("example failed: {error}")),
        Err(error) => failures.push(format!("example deadline: {error}")),
    }
    if let Err(error) = killed {
        failures.push(format!("could not stop tmux: {error}"));
    }
    if let Err(error) = closed {
        failures.push(format!("could not close the client: {error}"));
    }
    if cleanup_failed {
        let retained = directory.keep();
        failures.push(format!(
            "left the temporary directory at {}",
            retained.display()
        ));
    } else if let Err(error) = directory.close() {
        failures.push(format!("could not remove the directory: {error}"));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}
```

```console
$ cargo +1.97.1 run --quiet --bin batching
```

Expected output:

```text
sequential: 3 dispatches; one, two
folding: 2 dispatches; one, two
refused plan: failed, skipped
```

## References to newly created objects

`Plan::add(NewWindow::new(...))` returns a window slot, not a live `Window`.
Its [`Slot::pane`](../../reference/libtmux_core-plan-slot-pane/) points to the first pane
that operation will create. The later
`SendKeys` operations use that typed reference, so the program does not guess
an ID or query tmux between recording steps.

Slots belong to their creating plan and must refer to an earlier compatible
operation. [`validate()`](../../reference/libtmux_core-plan-plan-validate/) checks those
relationships before execution.
[`Server::run_plan`](../../reference/libtmux-tokio-server-run_plan/) validates
them again; a rejected recording dispatches no recorded operation. Some
version-sensitive preflight checks may still query metadata.

## Choose the evidence you need

| Planner | Grouping | Failure evidence |
| --- | --- | --- |
| `Sequential` | One invocation per operation | Separate status for each dispatched operation |
| `Folding` | Compatible neighboring operations share an invocation | One status for a combined group |

Folding runs a creation alone, because later operations need the ID it
returns, then shares one invocation between the two inputs that target the
new pane. The three and two counts describe this specific three-operation
plan.
[`dispatches()`](../../reference/libtmux-tokio-plan-planresult-dispatches/) excludes metadata and
preflight probes; it is not a count of every tmux process the application
starts. Setup, verification, and cleanup also issue commands.

Folding preserves the intended successful work. It reduces how precisely a
failed combined invocation can be attributed. Measure real workload latency
before selecting it for speed, and do not report a successful plan as proof
that a program inside a pane finished. This example separately waits for its
expected captured lines.

## Handle refusal and partial effects

[`PlanResult::is_complete()`](../../reference/libtmux-tokio-plan-planresult-is_complete/)
is true only when every operation is known to have completed. A tmux refusal
of anything other than a creation or a capture comes back inside
[`Ok(PlanResult)`](../../reference/libtmux-tokio-plan-planresult/), so check
each operation, not only the outer `Result`. `operations()` retains recording
order.

| Outcome | What it establishes |
| --- | --- |
| `Complete` | tmux accepted the operation |
| `Failed` | The individually attributable operation was refused |
| `Skipped` | The operation was not dispatched or did not run after an earlier failure |
| `Unknown` | A failed combined invocation does not identify this member's outcome |

The final plan creates a window, kills its pane, sends input to that pane,
and then creates `must-not-exist`. Sequential execution identifies the input
as `Failed` and the last creation as `Skipped`; the program also verifies that
no later window appeared. When a combined invocation fails, its members are
`Unknown` instead of `Failed`. Do not silently treat unknown as success or
infer that none of the group ran.

A refused creation or capture, an invalid plan, unreachable tmux, or a
transport failure returns [`Err`](https://doc.rust-lang.org/std/result/enum.Result.html#variant.Err) rather than [`Ok(PlanResult)`](../../reference/libtmux-tokio-plan-planresult/).
When such an error follows a completed step, `Error::PlanInterrupted` keeps
the results of the steps that ran. Cancellation can leave dispatched
operations applied while losing the report. Inspect state before retrying;
re-running a plan runs the whole recording again and is not a rollback or
resume operation.

## Cleanup and other routes

Each command has a five-second limit, and the workload has a ten-second
deadline. The program stops the tmux server it started and releases the client
even if a plan or assertion fails. A cleanup failure keeps the private
directory and reports its path.

Plans can also run through control mode when both features are enabled:
[`sender.run_plan(&plan)`](../../reference/libtmux-tokio-control-controlsender-run_plan/)
sends recorded operations over that connection, or
`routed.run_plan(&plan, planner)` uses a server returned by
`over_control_mode()`. On either route, commands that wait or print ambiguous
payloads use a separate tmux client. Through the sender, each operation
keeps its own outcome; through
`routed.run_plan(&plan, Planner::Folding)`, a merged operation's outcome can be
`Unknown`. See [Control mode](../control-mode/) for connection ownership and
notification handling.

Source contracts: [Plan](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/plan.rs),
[planners](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/plan/planner.rs),
[outcomes](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/plan/report.rs),
and [Tokio execution](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio/plan/run.rs)
in the `libtmux` 0.4.8 release used above.

[control-mode-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L63
[plan-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L68
