//! Interactive bootstrap children preserve terminal and process ownership.
#![cfg(all(feature = "cli", target_os = "linux"))]
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

#[path = "support/fixture.rs"]
mod fixture;

use std::{process::Stdio, time::Duration};

#[tokio::test]
async fn bootstrap_terminal_signals_preserve_owned_and_borrowed_sessions() {
    for append in [false, true] {
        for action in ["INT", "TERM", "terminal-INT"] {
            terminal_case(action, append, false).await;
        }
    }
}

#[tokio::test]
async fn bootstrap_exit_between_status_and_stop_reads_keeps_report() {
    for append in [false, true] {
        terminal_case("exit-before-stop", append, false).await;
    }
}

#[tokio::test]
async fn bootstrap_stop_resume_keeps_foreground_ownership() {
    for action in ["terminal-TSTP", "background-resume", "background-read"] {
        for append in [false, true] {
            terminal_case(action, append, false).await;
        }
        terminal_case(action, false, true).await;
    }
}

#[tokio::test]
async fn bootstrap_exit_restores_terminal_and_retains_leader_through_drain() {
    for action in ["success", "failure", "pipe-owner-exits"] {
        terminal_case(action, false, false).await;
    }
    terminal_case("TERM", false, true).await;
}

#[tokio::test]
async fn bootstrap_exec_waits_for_foreground_handoff() {
    let report = terminal_case("foreground-handoff", false, false).await;
    let terminal = report["terminal"]
        .as_str()
        .expect("fixture reports PTY output");
    assert!(
        terminal.contains("SCRIPT_STDOUT") && terminal.contains("SCRIPT_STDERR"),
        "{report}"
    );
    println!("CLI status {}\n{terminal}", report["status"]);
}

// Run the same PTY case in fresh processes so the two selections never
// change the environment of other tests running in this binary.
#[tokio::test]
async fn terminal_fixture_resolves_tmux_from_path() {
    const CHILD: &str = "LIBTMUX_TEST_PTY_PATH_CHILD";
    if std::env::var_os(CHILD).is_some() {
        terminal_case("success", false, false).await;
        return;
    }
    for pin in [None, Some("tmux")] {
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "terminal_fixture_resolves_tmux_from_path"])
            .env(CHILD, "1")
            .env_remove("LIBTMUX_TEST_TMUX");
        if let Some(pin) = pin {
            child.env("LIBTMUX_TEST_TMUX", pin);
        }
        let output = child.output().await.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "LIBTMUX_TEST_TMUX={pin:?}: {stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

async fn terminal_case(action: &str, append: bool, tostop: bool) -> serde_json::Value {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let directory = fixture::directory().unwrap();
    let helper = directory.path().join("terminal_lifecycle.py");
    std::fs::write(&helper, include_str!("fixtures/terminal_lifecycle.py")).unwrap();
    let mut command = tokio::process::Command::new("python3");
    command
        .arg(&helper)
        .arg(env!("CARGO_BIN_EXE_tmux-workspace"))
        .arg(
            guard
                .server()
                .resolved_tmux_executable()
                .expect("fixture tmux executable resolves"),
        )
        .arg("--socket")
        .arg(guard.socket_path())
        .arg("--fixture-root")
        .arg(directory.path())
        .args(["--action", action])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if append {
        command.arg("--append");
    }
    if tostop {
        command.arg("--tostop");
    }
    let output = tokio::time::timeout(Duration::from_secs(25), command.output())
        .await
        .expect("bounded terminal fixture")
        .unwrap();
    guard.shutdown().await.unwrap();
    assert!(
        output.status.success(),
        "{action} append={append} tostop={tostop}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["pass"], true, "{result}");
    result
}
