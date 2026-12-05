//! One workload, every execution mode, side by side.
//!
//! The same plan runs up to five ways. The command count and the proof
//! depend on how it runs. Each mode leaves the same tmux state to query.
//!
//! ```console
//! $ cargo run --example matrix \
//!     --features plan,control-mode,query
//! ```
//!
//! The `processes` column is counted, not asserted: every tmux the example
//! starts goes through a wrapper that logs each start before it runs the real
//! executable, and a row reports how many lines its run added.
//! Pass `-- --baseline` to compare only the subprocess modes on every
//! supported tmux release. Control rows otherwise require tmux 3.7.

#![allow(clippy::expect_used, clippy::print_stdout, reason = "an example")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use libtmux_tokio::plan::{
    Attribution, NewSession, NewWindow, Outcome, Plan, Planner, SelectPane,
    SendKeys, SetOption,
};
use libtmux_tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux_tokio::{Server, Session};
type ExampleError = Box<dyn std::error::Error>;

/// One row of the comparison.
struct Row {
    mode: &'static str,
    feature: &'static str,
    dispatches: usize,
    processes: usize,
    elapsed: Duration,
    attribution: &'static str,
    query: String,
}

/// A `tmux` that logs each start, then runs the real one in its place.
///
/// The log gains one line per process, whatever its arguments hold, so a
/// mode that fell back to a subprocess, or spent two where it claims one,
/// changes the table rather than only the prose around it.
struct Witness {
    directory: tempfile::TempDir,
}

impl Witness {
    fn new() -> Self {
        let root = std::path::Path::new("/tmp/libtmux-rs-dev");
        std::fs::create_dir_all(root).expect("example directory");
        let directory = tempfile::Builder::new()
            .prefix("matrix-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(root)
            .expect("private socket directory");
        std::fs::write(
            directory.path().join("owner"),
            std::process::id().to_string(),
        )
        .expect("the example owns its directory");
        let witness = Self { directory };
        let script = b"#!/bin/sh\n\
            printf 'start\\n' >> \"${0%/*}/started.log\"\n\
            exec tmux \"$@\"\n";
        std::fs::write(witness.executable(), script)
            .expect("the wrapper is written");
        std::fs::set_permissions(
            witness.executable(),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("the wrapper is executable");
        std::fs::write(witness.log(), "").expect("the log starts empty");
        witness
    }

    fn executable(&self) -> PathBuf {
        self.directory.path().join("tmux")
    }

    fn log(&self) -> PathBuf {
        self.directory.path().join("started.log")
    }

    fn server(&self) -> Result<Server, libtmux_tokio::Error> {
        Server::builder()
            .socket_path(self.directory.path().join("tmux.sock"))
            .config_file("/dev/null")
            .tmux_executable(self.executable())
            .build()
    }

    /// How many tmux processes have started so far.
    fn started(&self) -> std::io::Result<usize> {
        Ok(std::fs::read_to_string(self.log())?.lines().count())
    }
}

/// The workload: build a session, split it, decorate the new pane, focus back.
///
/// It is deliberately ordinary. The point is not that it is clever but that
/// every mode below produces the same tmux state from it.
fn workload(name: &str) -> Plan {
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new(name).window_name("editor"));
    // Focused, so the creation can share its invocation with the two
    // operations that decorate its pane.
    let window = plan.add(NewWindow::new(session).name("build").focus());
    plan.add(SendKeys::new(window.pane()).text("# built").enter());
    plan.add(SendKeys::new(window.pane()).text("# ready").enter());
    plan.add(SetOption::window(
        session.window(),
        "synchronize-panes",
        "off",
    ));
    plan.add(SelectPane::new(session.pane()));
    plan
}

/// Read the built session back the same way in every mode.
///
/// This is the "query output" column: if a mode changed what was built, this
/// is where it would show.
async fn query(server: &Server, session: &str) -> Result<String, ExampleError> {
    // Scoped to the session the workload built: the control-mode rows need a
    // session of their own to attach to, and counting the whole server would
    // compare that fixture rather than the work.
    let session = server
        .session(session)
        .await?
        .ok_or("the workload did not build its session")?;
    let windows = session.windows().await?;
    let mut panes = Vec::new();
    for window in &windows {
        panes.extend(window.panes().await?);
    }

    let fields = libtmux_tokio::Pane::filter_fields();
    let active = panes.iter().matching(&fields.pane_active.eq(true)).count();
    Ok(format!(
        "{} panes, {} windows, {active} active",
        panes.len(),
        windows.len()
    ))
}

/// How each outcome column is summarised.
fn fidelity(
    outcomes: impl IntoIterator<Item = Outcome>,
    attribution: Attribution,
) -> &'static str {
    if outcomes
        .into_iter()
        .any(|outcome| outcome == Outcome::Unknown)
    {
        return "unknown";
    }
    match attribution {
        Attribution::PerCommand => "per-command",
        Attribution::Merged => "merged",
    }
}

async fn run_subprocess(
    witness: &Witness,
    server: &Server,
    mode: &'static str,
    planner: Planner,
    name: &str,
) -> Result<Row, ExampleError> {
    let plan = workload(name);
    let before = witness.started()?;
    let started = Instant::now();
    let result = server.run_plan(&plan, planner).await?;
    let elapsed = started.elapsed();
    let processes = witness.started()? - before;

    let attribution = result
        .steps()
        .iter()
        .map(libtmux_tokio::plan::StepOutcome::attribution)
        .fold(Attribution::PerCommand, |worst, next| {
            if next == Attribution::Merged {
                next
            } else {
                worst
            }
        });
    let row = Row {
        mode,
        feature: "plan",
        dispatches: result.dispatches(),
        processes,
        elapsed,
        attribution: fidelity(
            result
                .operations()
                .iter()
                .map(libtmux_tokio::plan::OperationReport::outcome),
            attribution,
        ),
        query: query(server, name).await?,
    };

    Ok(row)
}

/// Which way a plan reaches tmux over one control-mode connection.
#[derive(Clone, Copy)]
enum Connection {
    /// `ControlSender::run_plan` runs a plan on the attached daemon.
    Streaming,
    /// `Server::run_plan` through `Server::over_control_mode`, a route the
    /// whole typed API can take.
    Routed,
}

async fn run_control_mode(
    witness: &Witness,
    server: &Server,
    host: &Session,
    connection: Connection,
    name: &str,
) -> Result<Row, ExampleError> {
    // Counted from here, so the connection's own process is in the row.
    let before = witness.started()?;
    let control =
        libtmux_tokio::control::ControlMode::attach(server, host.id()).await?;
    let (sender, events) = control.split();

    let plan = workload(name);
    let started = Instant::now();
    let (mode, result) = match connection {
        Connection::Streaming => {
            ("control-mode/streaming", sender.run_plan(&plan).await)
        }
        Connection::Routed => {
            let routed = server.over_control_mode(&sender).await?;
            (
                "control-mode/routed",
                routed.run_plan(&plan, Planner::Sequential).await,
            )
        }
    };
    let result = result?;
    let elapsed = started.elapsed();
    let processes = witness.started()? - before;

    let row = Row {
        mode,
        feature: "plan,control-mode",
        dispatches: result.dispatches(),
        processes,
        elapsed,
        attribution: fidelity(
            result
                .operations()
                .iter()
                .map(libtmux_tokio::plan::OperationReport::outcome),
            Attribution::PerCommand,
        ),
        query: query(server, name).await?,
    };

    events.shutdown().await?;
    Ok(row)
}

async fn compare(
    witness: &Witness,
    server: &Server,
) -> Result<(), ExampleError> {
    let receipt = server.new_session("matrix-host").await?;
    let host = server.inspect_session(&receipt).await?;
    let mut rows = vec![
        run_subprocess(
            witness,
            server,
            "async/sequential",
            Planner::Sequential,
            "async-seq",
        )
        .await?,
        run_subprocess(
            witness,
            server,
            "async/folded",
            Planner::Folding,
            "async-fold",
        )
        .await?,
        run_subprocess(
            witness,
            server,
            "async/marked-fold",
            Planner::Marked,
            "async-marked",
        )
        .await?,
    ];
    if !std::env::args_os().any(|argument| argument == "--baseline") {
        if server
            .daemon_version()
            .await?
            .has_behavior(&libtmux_tokio::since::CONTROL_ACQUISITION)
        {
            for (connection, name) in [
                (Connection::Streaming, "control"),
                (Connection::Routed, "routed"),
            ] {
                rows.push(
                    run_control_mode(witness, server, &host, connection, name)
                        .await?,
                );
            }
        } else {
            println!(
                "control rows require tmux {}",
                libtmux_tokio::since::CONTROL_ACQUISITION
            );
        }
    }

    println!(
        "{:<24} {:<18} {:>10} {:>9} {:>9}  {:<12} query output",
        "mode", "feature", "dispatches", "processes", "wall", "attribution",
    );
    println!("{}", "-".repeat(118));
    for row in &rows {
        println!(
            "{:<24} {:<18} {:>10} {:>9} {:>8.0?}  {:<12} {}",
            row.mode,
            row.feature,
            row.dispatches,
            row.processes,
            row.elapsed,
            row.attribution,
            row.query,
        );
    }

    let queries: Vec<&str> =
        rows.iter().map(|row| row.query.as_str()).collect();
    println!();
    println!(
        "every mode built the same thing: {}",
        queries.windows(2).all(|pair| pair[0] == pair[1]),
    );
    println!(
        "dispatches ranged {}..{}, processes ranged {}..{}",
        rows.iter().map(|row| row.dispatches).min().unwrap_or(0),
        rows.iter().map(|row| row.dispatches).max().unwrap_or(0),
        rows.iter().map(|row| row.processes).min().unwrap_or(0),
        rows.iter().map(|row| row.processes).max().unwrap_or(0),
    );

    println!();
    what_a_fold_costs_when_something_fails(server).await
}

/// The price of sharing an invocation, paid only when something goes wrong.
///
/// Above, every mode succeeded and the folded rows read `merged` -- a shared
/// verdict that happened to be good news. This runs the same two operations
/// with a target tmux will refuse, so the difference is visible.
async fn what_a_fold_costs_when_something_fails(
    server: &Server,
) -> Result<(), ExampleError> {
    let absent: libtmux_tokio::PaneId = "%999".parse().expect("a pane id");

    println!("the same failure, dispatched two ways:");
    for planner in [Planner::Sequential, Planner::Folding] {
        let mut plan = Plan::new();
        plan.add(libtmux_tokio::plan::KillPane::new(absent.clone()));
        plan.add(SendKeys::new(absent.clone()).text("never runs").enter());

        let result = server.run_plan(&plan, planner).await?;
        println!(
            "  {:<12} {} dispatch(es) -> {:?}",
            format!("{planner:?}"),
            result.dispatches(),
            result
                .operations()
                .iter()
                .map(libtmux_tokio::plan::OperationReport::outcome)
                .collect::<Vec<_>>(),
        );
    }
    println!(
        "  Sequential names the failing operation; Folding cannot, because tmux"
    );
    println!("  reports one status for the group whichever member failed.");

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), ExampleError> {
    let witness = Witness::new();
    let server = witness.server()?;
    let comparison = compare(&witness, &server).await;
    let killed = server.kill().await;
    let cleanup =
        libtmux_tokio::Error::after_cleanup(killed, server.shutdown().await);
    if let Err(error) = cleanup {
        let path = witness.directory.keep();
        let operation = comparison
            .err()
            .map_or_else(String::new, |e| format!("comparison: {e}; "));
        return Err(format!(
            "{operation}cleanup: {error}; inspect {}",
            path.display()
        )
        .into());
    }
    witness.directory.close()?;
    comparison
}
