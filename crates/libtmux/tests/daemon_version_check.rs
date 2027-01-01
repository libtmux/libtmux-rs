//! Daemon floor enforcement across native versions and dispatch lifetimes.

#![cfg(feature = "test-support")]
#![expect(
    clippy::expect_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

#[path = "support/fixture.rs"]
mod fixture;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Output};
use std::time::Duration;

use libtmux::tokio::test::TestServer;
use libtmux::tokio::{Command, CommandChain, Error, NewSession, PaneProgram, Server};
use libtmux_core::Effect;

/// Read the variable that gates a real-tmux case.
///
/// A lane lists the variables it provides in `LIBTMUX_REQUIRE_NATIVE`,
/// comma-separated. A case gated on a listed variable that is unset or empty
/// fails, so a lane whose setup did not export it cannot pass by skipping.
fn gated(variable: &str) -> Option<std::ffi::OsString> {
    if let Some(value) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
        return Some(value);
    }
    let required = std::env::var("LIBTMUX_REQUIRE_NATIVE").unwrap_or_default();
    assert!(
        !required.split(',').any(|name| name.trim() == variable),
        "{variable} is listed in LIBTMUX_REQUIRE_NATIVE but is unset"
    );
    eprintln!("{variable} unset; case skipped");
    None
}

fn optional_binary(variable: &str) -> Option<PathBuf> {
    gated(variable).map(PathBuf::from)
}

fn current_binary() -> PathBuf {
    std::env::var_os("LIBTMUX_TEST_TMUX").map_or_else(|| PathBuf::from("tmux"), PathBuf::from)
}

fn native(binary: &Path, socket: &Path, args: &[&OsStr]) -> Output {
    ProcessCommand::new(binary)
        .arg("-S")
        .arg(socket)
        .arg("-f")
        .arg("/dev/null")
        .args(args)
        .env_remove("TMUX")
        .output()
        .expect("native tmux client starts")
}

/// A native `kill-server` returns while the daemon is still exiting. A client
/// that connects in that window sees `server exited unexpectedly` or an empty
/// success, neither of which the version check may read as a version, so wait until
/// the socket reports no server before the next library call.
fn wait_until_gone(binary: &Path, socket: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let output = native(
            binary,
            socket,
            &[OsStr::new("-N"), OsStr::new("list-sessions")],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no server running") || stderr.contains("error connecting") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "daemon still answering after kill-server: {stderr}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn assert_unsupported(error: &Error, version: &str) {
    let source = match error {
        Error::OperationFailure {
            effect,
            receipt,
            source,
            ..
        } => {
            assert_eq!(*effect, Effect::NotSubmitted, "{error:?}");
            assert!(
                receipt.is_none(),
                "a refused operation created nothing: {error:?}"
            );
            source.as_ref()
        }
        error => error,
    };
    assert!(
        matches!(source, Error::UnsupportedTmuxVersion { .. }),
        "{error:?}"
    );
    assert_eq!(error.kind(), libtmux::tokio::ErrorKind::UnsupportedVersion);
    assert!(!error.is_transient(), "{error:?}");
    assert_eq!(error.found_version().expect("found version").raw(), version);
    assert_eq!(
        error.minimum_version().expect("minimum").to_string(),
        "3.3a"
    );
}

fn assert_not_submitted_unsupported(error: &Error, version: &str) {
    assert_eq!(error.operation_effect(), Some(Effect::NotSubmitted));
    assert_unsupported(error, version);
}

#[tokio::test]
async fn real_tmux_compat_old_daemon_refuses_all_dispatch_paths() {
    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let guard = TestServer::builder()
        .tmux_executable(&old)
        .start()
        .await
        .expect("old daemon starts");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(current_binary())
        .build()
        .expect("client configured");
    let raw = server
        .cmd(
            Command::new("set-buffer")
                .arg("-b")
                .arg("refused")
                .arg("payload"),
        )
        .await
        .expect_err("public raw effects refuse");
    assert_unsupported(&raw, "3.2a");
    let typed = server
        .new_session("refused")
        .await
        .expect_err("typed creation refuses");
    assert_not_submitted_unsupported(&typed, "3.2a");
    let chain = server
        .chain(
            CommandChain::new(
                Command::new("new-session")
                    .arg("-d")
                    .arg("-s")
                    .arg("refused-chain"),
            )
            .then(
                Command::new("set-buffer")
                    .arg("-b")
                    .arg("refused-chain")
                    .arg("payload"),
            ),
        )
        .await
        .expect_err("whole chain refuses");
    assert_unsupported(&chain, "3.2a");
    let lock = server
        .lock_channel("refused-lock")
        .await
        .expect_err("unbounded dispatch also refuses");
    assert_unsupported(&lock, "3.2a");
    let listing = server
        .sessions()
        .await
        .expect_err("public reads enforce the floor");
    assert_unsupported(&listing, "3.2a");
    let layouts = server
        .validate_layouts(std::iter::empty())
        .await
        .expect_err("empty layout preflight still checks the product endpoint");
    assert_unsupported(&layouts, "3.2a");
    assert!(
        native(&old, guard.socket_path(), &[OsStr::new("list-sessions")])
            .stdout
            .is_empty()
    );
    assert!(
        native(&old, guard.socket_path(), &[OsStr::new("list-buffers")])
            .stdout
            .is_empty()
    );
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

#[tokio::test]
async fn real_tmux_compat_cold_old_executable_refuses_before_starting() {
    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let directory = fixture::directory().expect("owned fixture directory");
    let socket = directory.path().join("s");
    let server = Server::builder()
        .socket_path(&socket)
        .tmux_executable(old)
        .build()
        .expect("client configured");
    assert_eq!(
        server
            .capabilities()
            .await
            .expect("old executable diagnostics remain available")
            .tmux_version()
            .raw(),
        "3.2a"
    );
    let diagnostic = server
        .cmd(Command::new("-V"))
        .await
        .expect("native version flag remains available");
    assert_eq!(diagnostic.stdout(), b"tmux 3.2a\n");
    let help = server
        .cmd(Command::new("-h"))
        .await
        .expect("native help flag remains available");
    assert!(String::from_utf8_lossy(help.stderr()).contains("usage: tmux"));
    let error = server
        .chain(CommandChain::new(Command::new("-V")))
        .await
        .expect_err("chains do not exempt client flags from the version check");
    assert_unsupported(&error, "3.2a");
    let error = server
        .new_session("must-not-start")
        .await
        .expect_err("cold old executable refuses");
    assert_not_submitted_unsupported(&error, "3.2a");
    assert!(!socket.exists(), "no daemon was started");
    server.kill().await.expect("absent cleanup has no effect");
    assert!(!socket.exists());
    server.shutdown().await.expect("client shuts down");
}

#[tokio::test]
async fn real_tmux_compat_old_client_never_restarts_a_missing_daemon() {
    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let Some(minimum) = optional_binary("LIBTMUX_TEST_MINIMUM_TMUX") else {
        return;
    };
    let guard = TestServer::builder()
        .tmux_executable(&minimum)
        .start()
        .await
        .expect("minimum daemon starts");
    let directory = fixture::directory().expect("owned directory");
    let marker = directory.path().join("started");
    let config = directory.path().join("tmux.conf");
    std::fs::write(
        &config,
        format!("run-shell \"touch {}\"\n", shell_quote(marker.as_os_str())),
    )
    .expect("startup witness configured");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .config_file(&config)
        .tmux_executable(&old)
        .build()
        .expect("older client configured");
    let result = server
        .cmd(
            Command::new("display-message")
                .arg("-p")
                .arg("--")
                .arg("live"),
        )
        .await
        .expect("older client can operate on a supported live daemon");
    assert_eq!(result.stdout(), b"live\n");
    assert!(
        native(&minimum, guard.socket_path(), &[OsStr::new("kill-server")])
            .status
            .success()
    );
    let result = server.new_session("must-not-restart").await;
    let started = marker.exists();
    let cleanup = native(&old, guard.socket_path(), &[OsStr::new("kill-server")]);
    let _ = cleanup;
    assert!(
        result.is_err(),
        "the missing live endpoint refuses: {result:?}"
    );
    assert!(
        !started,
        "the configured old executable was never started as a daemon"
    );
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

#[tokio::test]
async fn real_tmux_compat_unpatched_3_3_is_below_the_floor() {
    let Some(binary) = optional_binary("LIBTMUX_TEST_BOUNDARY_TMUX") else {
        return;
    };
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .expect("3.3 daemon starts");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(current_binary())
        .build()
        .expect("client configured");
    let error = server
        .new_session("refused")
        .await
        .expect_err("3.3 is below 3.3a");
    assert_unsupported(&error, "3.3");
    assert!(
        native(&binary, guard.socket_path(), &[OsStr::new("list-sessions")])
            .stdout
            .is_empty()
    );
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// The version check refuses a daemon below the floor before the owned
/// program's own release is compared. A daemon one release older runs nothing.
#[tokio::test]
async fn real_tmux_compat_unpatched_3_3_runs_no_owned_program() {
    let Some(binary) = optional_binary("LIBTMUX_TEST_BOUNDARY_TMUX") else {
        return;
    };
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .expect("3.3 daemon starts");
    let ran = guard.socket_path().with_file_name("program ran");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(current_binary())
        .build()
        .expect("client configured");
    let program = PaneProgram::new("touch").expect("a program").arg(&ran);
    let error = server
        .with_session(NewSession::new("owner"), async |session| {
            session.run_program(program, Duration::from_secs(5)).await
        })
        .await
        .expect_err("3.3 is below 3.3a");
    assert_unsupported(&error, "3.3");
    for listing in [
        &[OsStr::new("list-sessions")][..],
        &[OsStr::new("list-panes"), OsStr::new("-a")][..],
    ] {
        let output = native(&binary, guard.socket_path(), listing);
        assert!(output.stdout.is_empty(), "{listing:?}: {output:?}");
    }
    assert!(!ran.exists(), "the program never started");
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

#[tokio::test]
async fn real_tmux_compat_minimum_daemon_accepts_newer_clients() {
    let Some(binary) = optional_binary("LIBTMUX_TEST_MINIMUM_TMUX") else {
        return;
    };
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .expect("3.3a daemon starts");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(current_binary())
        .build()
        .expect("newer client configured");
    let receipt = server
        .new_session("supported")
        .await
        .expect("minimum daemon accepts typed creation");
    let mut session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");
    let panes = session
        .panes()
        .await
        .expect("minimum daemon hydrates panes through a newer client");
    let pane = panes.first().expect("the session has a pane");
    assert_eq!(
        server.panes().await.expect("pane listing decodes")[0].id(),
        pane.id()
    );
    let result = session
        .cmd(
            Command::new("display-message")
                .arg("-p")
                .arg("--")
                .arg("scoped"),
        )
        .await
        .expect("scoped raw dispatch works");
    assert_eq!(result.stdout(), b"scoped\n");
    session
        .rename("renamed")
        .await
        .expect("typed mutation works");
    let result = server
        .chain(
            CommandChain::new(
                Command::new("set-buffer")
                    .arg("-b")
                    .arg("a")
                    .sensitive_arg("first"),
            )
            .then(
                Command::new("set-buffer")
                    .arg("-b")
                    .arg("b")
                    .sensitive_arg("second"),
            ),
        )
        .await
        .expect("chain dispatch works");
    assert!(result.success());
    assert!(result.command().to_string().starts_with("\"set-buffer\" "));
    assert!(!result.command().to_string().contains("if-shell"));
    assert_eq!(result.command().sensitive_argument_count(), 2);
    server
        .lock_channel("supported-lock")
        .await
        .expect("unbounded lock dispatch works");
    server
        .unlock_channel("supported-lock")
        .await
        .expect("unlock works");
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// Shell that answers the hook-free version probe the way tmux does: it
/// refuses the marker string and reports the format-expanded text on stderr.
fn probe_report(version: &str) -> String {
    format!(
        "for a; do case $a in libtmux-version-*) m=${{a%%#*}};; esac; done; printf 'unknown command: %s{version}\\n' \"$m\" >&2; exit 1"
    )
}

fn query_report(version: &str) -> String {
    format!(
        "for a; do case $a in libtmux-version-*) printf '%s{version}\\n' \"${{a%%#*}}\"; exit 0;; esac; done; exit 1"
    )
}

fn wrapper(directory: &Path, body: &str) -> PathBuf {
    // Installing through the fixture helper waits out the `ETXTBSY` a process
    // forked by a parallel test can cause while the script is open for write.
    let path = directory.join("tmux-wrapper");
    libtmux::tokio::test::install_executable(&path, &format!("#!/bin/sh\n{body}\n"))
        .expect("wrapper installed");
    path
}

fn shell_quote(value: &OsStr) -> String {
    format!(
        "'{}'",
        value
            .to_str()
            .expect("test path is UTF-8")
            .replace('\'', "'\\''")
    )
}

/// What the version check answers for each thing a daemon's probe can say.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// A well-framed report that names no release.
    Unrecognized,
    /// Output that is not a version report, with the bytes the check read.
    Invalid(usize),
    /// The probe exited with a status and no report.
    ProbeFailed,
}

/// Run `new-session` against a wrapper whose probe answers `probe`, and
/// return the refusal together with whether the effect ever ran.
async fn refusal_for(probe: &str) -> (Error, bool) {
    let directory = fixture::directory().expect("owned fixture directory");
    let marker = directory.path().join("effect");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) {probe};; *) touch {}; exit 0;; esac",
            shell_quote(marker.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let error = server
        .cmd(Command::new("new-session").arg("-d"))
        .await
        .expect_err("unproved endpoint refuses");
    let ran = marker.exists();
    server.shutdown().await.expect("client shuts down");
    (error, ran)
}

fn assert_refusal(error: &Error, expected: Refusal, input: &str) {
    let matches = match (expected, error) {
        (Refusal::Unrecognized, Error::UnrecognizedTmuxVersion { .. })
        | (Refusal::ProbeFailed, Error::VersionProbeFailed { .. }) => true,
        (Refusal::Invalid(len), Error::InvalidVersionOutput { output_len }) => *output_len == len,
        _ => false,
    };
    assert!(matches, "{input}: expected {expected:?}, got {error:?}");
}

#[tokio::test]
async fn malformed_and_failed_probes_refuse_without_dispatching() {
    // The probe prints `unknown command: <marker><token>\n`; the check reads
    // the whole of stderr, so `output_len` counts the marker and the prefix.
    let probe_len =
        |token: &str| "unknown command: libtmux-version-0000000000000000-".len() + token.len() + 1;
    for (token, expected) in [
        ("unknown", Refusal::Unrecognized),
        ("3.3rc1", Refusal::Unrecognized),
        ("3.3a-rc1", Refusal::Unrecognized),
        ("next-3.3a", Refusal::Unrecognized),
        ("3.3a-extra", Refusal::Unrecognized),
        ("3.3a-master", Refusal::Unrecognized),
        ("openbsd-7.5", Refusal::Unrecognized),
        ("master", Refusal::Unrecognized),
        ("3.3a-dev", Refusal::Unrecognized),
        (
            "3.3a trailing",
            Refusal::Invalid(probe_len("3.3a trailing")),
        ),
    ] {
        let (error, ran) = refusal_for(&probe_report(token)).await;
        assert_refusal(&error, expected, token);
        assert!(!ran, "{token}: the effect was never dispatched");
    }
    let (error, ran) = refusal_for("exit 23").await;
    assert_refusal(&error, Refusal::ProbeFailed, "exit 23");
    assert!(!ran, "a failed probe dispatched nothing");
}

/// A stdout success is another program answering in tmux's place. The check
/// reads stderr, so that is the length it reports.
#[tokio::test]
async fn invalid_version_output_counts_the_bytes_the_check_read() {
    // Silent success: nothing on the stream that was read.
    let (error, ran) = refusal_for("printf 'tmux 3.3a\\n'").await;
    assert_refusal(&error, Refusal::Invalid(0), "stdout success");
    assert!(!ran);
    // Success with a stderr line: that line's length, not the framed copy.
    let (error, ran) = refusal_for("printf 'twelve bytes\\n' >&2").await;
    assert_refusal(&error, Refusal::Invalid(13), "stderr success");
    assert!(!ran);
}

/// `run-shell -C` arrived in tmux 3.2: a 3.1 daemon answers the probe with a
/// usage line. That is an unsupported daemon, not a transport or parse error.
#[tokio::test]
async fn a_daemon_older_than_the_probe_is_refused_as_unsupported() {
    let directory = fixture::directory().expect("owned fixture directory");
    let marker = directory.path().join("effect");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) echo 'usage: run-shell [-b] [-t target-pane] shell-command' >&2; exit 1;; *) touch {}; exit 0;; esac",
            shell_quote(marker.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let error = server
        .cmd(Command::new("new-session").arg("-d"))
        .await
        .expect_err("a pre-3.2 daemon is refused");
    assert_unsupported(&error, "older than 3.2");
    assert_eq!(error.kind(), libtmux::tokio::ErrorKind::UnsupportedVersion);
    let message = error.to_string();
    assert!(
        message.starts_with(
            "tmux older than 3.2 is not supported; libtmux requires tmux 3.3a or newer"
        ),
        "{message}"
    );
    assert!(
        message.contains("Upgrade tmux and restart the server"),
        "{message}"
    );
    assert!(!marker.exists(), "nothing was sent to the daemon");
    server.shutdown().await.expect("client shuts down");
}

/// The version check refuses a daemon below the floor before the owned
/// program's own release is compared. No command is sent: not the session, not
/// the window and not the program.
#[tokio::test]
async fn an_owned_program_is_refused_below_the_floor_before_tmux_is_asked() {
    for version in ["3.3", "3.2a"] {
        let directory = fixture::directory().expect("owned fixture directory");
        let sent = directory.path().join("sent");
        let executable = wrapper(
            directory.path(),
            &format!(
                "case \"$*\" in *libtmux-version-*) {};; *) printf '%s\\n' \"$*\" >> {}; exit 0;; esac",
                probe_report(version),
                shell_quote(sent.as_os_str())
            ),
        );
        let server = Server::builder()
            .socket_path(directory.path().join("s"))
            .tmux_executable(executable)
            .build()
            .expect("client configured");
        let program = PaneProgram::new("true").expect("a program");
        let error = server
            .with_session(NewSession::new("owner"), async |session| {
                session.run_program(program, Duration::from_secs(5)).await
            })
            .await
            .expect_err("a daemon below the floor runs no program");
        assert_unsupported(&error, version);
        assert!(
            !sent.exists(),
            "{version}: {:?} reached tmux",
            std::fs::read_to_string(&sent)
        );
        server.shutdown().await.expect("client shuts down");
    }
}

/// The blocking client refuses the same daemons, and sends them nothing.
#[cfg(feature = "blocking")]
#[test]
fn a_blocking_owned_program_is_refused_below_the_floor_before_tmux_is_asked() {
    use libtmux::blocking::{ErrorKind, Server};

    for version in ["3.3", "3.2a"] {
        let directory = fixture::directory().expect("owned fixture directory");
        let sent = directory.path().join("sent");
        let executable = wrapper(
            directory.path(),
            &format!(
                "case \"$*\" in *libtmux-version-*) {};; *) printf '%s\\n' \"$*\" >> {}; exit 0;; esac",
                probe_report(version),
                shell_quote(sent.as_os_str())
            ),
        );
        let server = Server::builder()
            .socket_path(directory.path().join("s"))
            .tmux_executable(executable)
            .build()
            .expect("client configured");
        let program = PaneProgram::new("true").expect("a program");
        let error = server
            .with_session(NewSession::new("owner"), |session| {
                session.run_program(program, Duration::from_secs(5))
            })
            .expect_err("a daemon below the floor runs no program");
        assert_eq!(error.kind(), ErrorKind::UnsupportedVersion, "{error:?}");
        assert_eq!(error.found_version().expect("found version").raw(), version);
        assert_eq!(
            error.minimum_version().expect("minimum").to_string(),
            "3.3a"
        );
        assert!(
            !sent.exists(),
            "{version}: {:?} reached tmux",
            std::fs::read_to_string(&sent)
        );
        server.shutdown().expect("client shuts down");
    }
}

/// A stand-in for tmux that answers as an older daemon once `$0.older` exists.
///
/// It records what else it is asked for then, and carries out nothing.
fn replaced_by_3_5a(directory: &Path) -> PathBuf {
    wrapper(
        directory,
        &format!(
            r#"if [ -e "$0.older" ]; then
                case "$*" in
                  *list-commands*) {query};;
                  *libtmux-version-*) {probe};;
                  *) printf '%s\n' "$*" >> "$0.sent"; exit 1;;
                esac
            fi
            exec {tmux} "$@""#,
            query = query_report("3.5a"),
            probe = probe_report("3.5a"),
            tmux = shell_quote(current_binary().as_os_str()),
        ),
    )
}

/// A session handle outlives its daemon, and an older one can take the socket.
#[tokio::test]
async fn a_kept_session_is_refused_an_owned_program_by_an_older_daemon() {
    let guard = TestServer::new().await.expect("tmux starts");
    guard.session("owner").await.expect("a session");
    let directory = fixture::directory().expect("owned fixture directory");
    let executable = replaced_by_3_5a(directory.path());
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("client configured");
    let session = server.sessions().await.expect("sessions").remove(0);
    std::fs::write(executable.with_extension("older"), "").expect("the daemon is replaced");
    let program = PaneProgram::new("true").expect("a program");
    let error = session
        .run_program(program, Duration::from_secs(5))
        .await
        .expect_err("3.5a runs no owned program");
    assert!(
        matches!(error, Error::UnsupportedCapability { .. }),
        "{error:?}"
    );
    let sent = std::fs::read_to_string(executable.with_extension("sent"));
    assert!(sent.is_err(), "{sent:?} reached tmux");
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// The blocking client asks again too.
#[cfg(feature = "blocking")]
#[test]
fn a_blocking_kept_session_is_refused_an_owned_program_by_an_older_daemon() {
    use libtmux::blocking::{Error, Server, test::TestServer};

    let guard = TestServer::new().expect("tmux starts");
    guard.session("owner").expect("a session");
    let directory = fixture::directory().expect("owned fixture directory");
    let executable = replaced_by_3_5a(directory.path());
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("client configured");
    let session = server.sessions().expect("sessions").remove(0);
    std::fs::write(executable.with_extension("older"), "").expect("the daemon is replaced");
    let program = PaneProgram::new("true").expect("a program");
    let error = session
        .run_program(program, Duration::from_secs(5))
        .expect_err("3.5a runs no owned program");
    assert!(
        matches!(error, Error::UnsupportedCapability { .. }),
        "{error:?}"
    );
    let sent = std::fs::read_to_string(executable.with_extension("sent"));
    assert!(sent.is_err(), "{sent:?} reached tmux");
    server.shutdown().expect("client shuts down");
    guard.shutdown().expect("fixture shuts down");
}

/// A pre-3.2 daemon that holds the client's stdout open is refused at once.
///
/// tmux 3.1 and older keep the client's stdout open after the client exits.
/// The double does the same with a background process, so a probe that read
/// stdout to its end would wait for that process instead of the refusal.
#[tokio::test]
async fn a_pre_probe_daemon_holding_stdout_is_refused_promptly() {
    let directory = fixture::directory().expect("owned fixture directory");
    let holder = directory.path().join("holder.pid");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) sleep 20 2>/dev/null & echo $! > {}; echo 'usage: run-shell [-b] [-t target-pane] shell-command' >&2; exit 1;; *) exit 0;; esac",
            shell_quote(holder.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .default_timeout(Duration::from_secs(30))
        .build()
        .expect("client configured");
    let started = std::time::Instant::now();
    let error = server
        .cmd(Command::new("new-session").arg("-d"))
        .await
        .expect_err("a pre-3.2 daemon is refused");
    let elapsed = started.elapsed();
    if let Ok(pid) = std::fs::read_to_string(&holder) {
        let _ = ProcessCommand::new("kill").arg(pid.trim()).status();
    }
    assert_unsupported(&error, "older than 3.2");
    assert!(
        elapsed < Duration::from_secs(5),
        "the refusal waited {elapsed:?} for a stdout the daemon kept open"
    );
    server.shutdown().await.expect("client shuts down");
}

/// A real tmux 3.0a or 3.1c daemon behind a current client is refused.
///
/// The daemon keeps the client's stdout open after the client exits, and
/// answers the probe with a usage line (3.1c) or a protocol mismatch (3.0a).
#[tokio::test]
async fn real_tmux_compat_pre_probe_daemon_behind_a_current_client_is_refused() {
    let Some(old) = optional_binary("LIBTMUX_TEST_PRE_PROBE_TMUX") else {
        return;
    };
    let directory = fixture::directory().expect("owned fixture directory");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(directory.path()).unwrap().permissions(),
        ) & 0o7777,
        0o700,
    );
    let socket = directory.path().join("s");
    let started = native(
        &old,
        &socket,
        &[OsStr::new("new-session"), OsStr::new("-d")],
    );
    assert!(started.status.success(), "{started:?}");
    let server = Server::builder()
        .socket_path(&socket)
        .tmux_executable(current_binary())
        .default_timeout(Duration::from_secs(30))
        .build()
        .expect("client configured");
    let started = std::time::Instant::now();
    let error = server
        .new_session("refused")
        .await
        .expect_err("a pre-3.2 daemon is refused");
    let elapsed = started.elapsed();
    let listing = native(&old, &socket, &[OsStr::new("list-sessions")]);
    native(&old, &socket, &[OsStr::new("kill-server")]);
    assert_not_submitted_unsupported(&error, "older than 3.2");
    assert!(
        error
            .to_string()
            .contains("tmux older than 3.2 is not supported"),
        "{error}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the refusal waited {elapsed:?} for a stdout the daemon kept open"
    );
    assert_eq!(
        String::from_utf8_lossy(&listing.stdout).lines().count(),
        1,
        "only the native session exists: {listing:?}"
    );
    server.shutdown().await.expect("client shuts down");
}

/// A real tmux older than the probe: the configured executable is a 3.0a or
/// 3.1c build, so the client itself rejects the probe's flags.
#[tokio::test]
async fn real_tmux_compat_pre_probe_daemon_is_refused_as_unsupported() {
    let Some(old) = optional_binary("LIBTMUX_TEST_PRE_PROBE_TMUX") else {
        return;
    };
    let directory = fixture::directory().expect("owned fixture directory");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(directory.path()).unwrap().permissions(),
        ) & 0o7777,
        0o700,
    );
    let socket = directory.path().join("s");
    let started = native(
        &old,
        &socket,
        &[OsStr::new("new-session"), OsStr::new("-d")],
    );
    assert!(started.status.success(), "{started:?}");
    let server = Server::builder()
        .socket_path(&socket)
        .tmux_executable(&old)
        .build()
        .expect("client configured");
    let error = server
        .new_session("refused")
        .await
        .expect_err("a pre-3.2 daemon is refused");
    assert_not_submitted_unsupported(&error, "older than 3.2");
    assert!(
        error
            .to_string()
            .contains("tmux older than 3.2 is not supported"),
        "{error}"
    );
    let listing = native(&old, &socket, &[OsStr::new("list-sessions")]);
    assert_eq!(
        String::from_utf8_lossy(&listing.stdout).lines().count(),
        1,
        "only the native session exists: {listing:?}"
    );
    native(&old, &socket, &[OsStr::new("kill-server")]);
    server.shutdown().await.expect("client shuts down");
}

/// Discovery asks the daemon on each call. Commands share their admission check.
#[tokio::test]
async fn daemon_version_is_fresh_while_admission_stays_cached() {
    let directory = fixture::directory().expect("owned fixture directory");
    let log = directory.path().join("probes");
    let executable = wrapper(
        directory.path(),
        &format!(
            r#"case "$*" in
              *list-commands*) echo query >> {log}; {query};;
              *libtmux-version-*) echo probe >> {log}; {probe};;
              *) exit 0;;
            esac"#,
            log = shell_quote(log.as_os_str()),
            query = query_report("3.7d"),
            probe = probe_report("3.7d"),
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    for _ in 0..2 {
        let version = server.daemon_version().await.expect("a supported daemon");
        assert_eq!(version.raw(), "3.7d");
        let listing = server.cmd(Command::new("list-sessions")).await.unwrap();
        assert!(listing.success());
    }
    let probes = std::fs::read_to_string(&log).expect("probe log");
    assert_eq!(probes, "query\nprobe\nquery\n");
    server.shutdown().await.expect("client shuts down");
}

/// The accessor refuses what the version check refuses.
#[tokio::test]
async fn daemon_version_refuses_what_the_check_refuses() {
    for (reported, unrecognized) in [("3.2a", false), ("openbsd-7.5", true)] {
        let directory = fixture::directory().expect("owned fixture directory");
        let executable = wrapper(directory.path(), &query_report(reported));
        let server = Server::builder()
            .socket_path(directory.path().join("s"))
            .tmux_executable(executable)
            .build()
            .expect("client configured");
        let error = server
            .daemon_version()
            .await
            .expect_err("the daemon is refused");
        assert_eq!(
            matches!(error, Error::UnrecognizedTmuxVersion { .. }),
            unrecognized,
            "{reported}: {error:?}"
        );
        assert_eq!(error.kind(), libtmux::tokio::ErrorKind::UnsupportedVersion);
        server.shutdown().await.expect("client shuts down");
    }
}

/// A report that names no release cannot be compared with the floor, so it is
/// refused as unrecognized rather than described as too old.
#[tokio::test]
async fn a_version_that_names_no_release_is_refused_as_unrecognized() {
    for reported in [
        "master",
        "openbsd-7.5",
        "3.3a-dev",
        "3.3a-master",
        "next-3.3a",
        "3.3a-extra",
    ] {
        let (error, ran) = refusal_for(&probe_report(reported)).await;
        assert!(!ran, "{reported}: nothing was sent");
        assert!(
            matches!(error, Error::UnrecognizedTmuxVersion { .. }),
            "{reported}: {error:?}"
        );
        assert_eq!(error.kind(), libtmux::tokio::ErrorKind::UnsupportedVersion);
        assert_eq!(
            error.found_version().expect("found version").raw(),
            reported
        );
        let message = error.to_string();
        assert!(
            !message.contains("below") && !message.contains("needs"),
            "{message}"
        );
        assert!(message.contains("released tmux build"), "{message}");
    }
    // The control: a plain old release still reads as too old.
    let (error, ran) = refusal_for(&probe_report("3.2a")).await;
    assert!(!ran);
    assert_unsupported(&error, "3.2a");
}

/// `tmux -V` is the report for a daemon that is not running. Its token is
/// held to the same rule as the probe's.
#[tokio::test]
async fn a_cold_executable_naming_no_release_is_refused_as_unrecognized() {
    for (reported, expected) in [
        ("openbsd-7.5", Refusal::Unrecognized),
        ("3.3a-dev", Refusal::Unrecognized),
        (
            "3.3a trailing",
            Refusal::Invalid("tmux 3.3a trailing\n".len()),
        ),
    ] {
        let directory = fixture::directory().expect("owned fixture directory");
        let marker = directory.path().join("effect");
        let executable = wrapper(
            directory.path(),
            &format!(
                "case \"$*\" in *-V) printf 'tmux {reported}\\n';; *libtmux-version-*) printf 'no server running on fixture\\n' >&2; exit 1;; *) touch {};; esac",
                shell_quote(marker.as_os_str())
            ),
        );
        let server = Server::builder()
            .socket_path(directory.path().join("s"))
            .tmux_executable(executable)
            .build()
            .expect("client configured");
        let error = server
            .cmd(Command::new("new-session").arg("-d"))
            .await
            .expect_err("a cold executable naming no release is refused");
        assert_refusal(&error, expected, reported);
        assert!(!marker.exists(), "{reported}: nothing was sent");
        server.shutdown().await.expect("client shuts down");
    }
}

#[tokio::test]
async fn version_check_timeout_is_charged_to_the_logical_request() {
    let directory = fixture::directory().expect("owned fixture directory");
    let executable = wrapper(directory.path(), "exec sleep 30");
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .default_timeout(Duration::from_millis(100))
        .build()
        .expect("client configured");
    let error = server
        .cmd(Command::new("set-buffer").sensitive_arg("secret"))
        .await
        .expect_err("probe deadline expires");
    assert!(
        matches!(error, Error::Timeout { request_id: 1, ref command, before_dispatch: true, .. } if command.to_string().starts_with("\"set-buffer\" ")),
        "{error:?}"
    );
    assert!(error.is_transient(), "nothing was sent, so a retry is safe");
    assert!(error.to_string().ends_with("; nothing was sent"), "{error}");
    server
        .shutdown()
        .await
        .expect("shutdown reaps the cancelled probe");
}

#[tokio::test]
async fn version_check_and_dispatch_share_one_deadline() {
    let directory = fixture::directory().expect("owned fixture directory");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in -V) printf 'tmux 3.7d\\n';; *libtmux-version-*) sleep 0.2; {};; *) exec sleep 0.2;; esac",
            probe_report("3.7d")
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .default_timeout(Duration::from_millis(300))
        .build()
        .expect("client configured");
    let error = server
        .cmd(Command::new("set-buffer").sensitive_arg("secret"))
        .await
        .expect_err("two individually bounded phases exceed the shared deadline");
    assert!(
        matches!(
            error,
            Error::Timeout {
                request_id: 1,
                before_dispatch: false,
                ..
            }
        ),
        "the probe finished in time and the request itself ran out: {error:?}"
    );
    assert!(!error.is_transient(), "tmux may have run the request");
    server
        .shutdown()
        .await
        .expect("cancelled dispatch is reaped");
}

#[tokio::test]
async fn cancellation_during_version_check_reaps_the_probe() {
    let directory = fixture::directory().expect("owned fixture directory");
    let ready = directory.path().join("ready");
    let executable = wrapper(
        directory.path(),
        &format!(
            "printf '%s' \"$$\" > {}; exec sleep 30",
            shell_quote(ready.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let caller = server.clone();
    let task = tokio::spawn(async move { caller.cmd(Command::new("new-session").arg("-d")).await });
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&ready)
                .unwrap_or_default()
                .parse::<i32>()
            {
                break pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("probe starts");
    task.abort();
    assert!(task.await.expect_err("caller cancelled").is_cancelled());
    tokio::time::timeout(Duration::from_secs(5), server.shutdown())
        .await
        .expect("probe cleanup completes")
        .expect("executor shuts down");
    let pid = rustix::process::Pid::from_raw(pid).expect("positive PID");
    assert_eq!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    );
}

#[tokio::test]
async fn an_unrepresentable_deadline_retains_the_unbounded_budget() {
    let guard = TestServer::new().await.expect("daemon starts");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(current_binary())
        .default_timeout(Duration::MAX)
        .build()
        .expect("client configured");
    let result = server
        .cmd(
            Command::new("display-message")
                .arg("-p")
                .arg("--")
                .arg("bounded-by-caller"),
        )
        .await
        .expect("Duration::MAX does not overflow the version check");
    assert_eq!(result.stdout(), b"bounded-by-caller\n");
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

#[cfg(feature = "control-mode")]
#[tokio::test]
async fn ordinary_fallback_does_not_read_a_later_diagnostic_as_replay_proof() {
    use libtmux::tokio::CommandChain;
    use libtmux::tokio::control::ControlMode;

    let guard = TestServer::new().await.expect("private daemon starts");
    let server = guard.server();
    if !server
        .daemon_version()
        .await
        .expect("daemon version")
        .has_behavior(&libtmux::tokio::since::CONTROL_ACQUISITION)
    {
        guard.shutdown().await.expect("ineligible fixture stops");
        return;
    }
    let session = guard.session("fence-payload").await.expect("session");
    let (sender, events) = ControlMode::attach(server, session.id())
        .await
        .expect("qualified client")
        .split();
    let routed = server
        .over_control_mode(&sender)
        .await
        .expect("bound routed handle");
    let result = routed
        .chain(
            CommandChain::new(
                Command::new("set-environment")
                    .arg("-g")
                    .arg("LIBTMUX_FENCE_EFFECT")
                    .arg("applied"),
            )
            .then(
                Command::new("run-shell")
                    .arg("-C")
                    .arg("libtmux-core-version-changed"),
            ),
        )
        .await;
    let effect = server
        .cmd(
            Command::new("show-environment")
                .arg("-g")
                .arg("LIBTMUX_FENCE_EFFECT"),
        )
        .await
        .expect("inspect the actual daemon effect");
    assert_eq!(effect.stdout(), b"LIBTMUX_FENCE_EFFECT=applied\n");
    let result = result.expect("a later diagnostic cannot prove that nothing was submitted");
    assert!(!result.success());
    assert_eq!(
        result.stderr(),
        b"unknown command: libtmux-core-version-changed\n"
    );
    events.shutdown().await.expect("control client stops");
    guard.shutdown().await.expect("private daemon stops");
}

/// An unparseable guard refusal cannot be forged into replay-safe evidence.
#[tokio::test]
async fn a_fence_failure_keeps_the_result_without_claiming_replay_safety() {
    let directory = fixture::directory().expect("owned fixture directory");
    let arguments = directory.path().join("arguments");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) {};; *) printf '%s\\n' \"$@\" > {}; printf 'syntax error\\n' >&2; exit 1;; esac",
            probe_report("3.7d"),
            shell_quote(arguments.as_os_str()),
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let result = server
        .cmd(Command::new("set-buffer").arg("-b").arg("fenced").arg("x"))
        .await
        .expect("the failing native result remains available");
    assert!(!result.success());
    assert_eq!(result.stderr(), b"syntax error\n");
    let sent = std::fs::read_to_string(arguments).expect("native argv was recorded");
    assert!(
        sent.lines().any(|word| word == "}"),
        "the stale branch cannot name an alias"
    );
    assert!(!sent.contains("libtmux-core-version-changed"));
    server.shutdown().await.expect("client shuts down");
}

/// A failed native guard invalidates its observation for the next admission.
#[tokio::test]
async fn a_fence_failure_rechecks_the_floor_on_the_next_call() {
    let directory = fixture::directory().expect("owned fixture directory");
    let attempts = directory.path().join("attempts");
    let swapped = directory.path().join("swapped");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) if [ -e {swapped} ]; then {old}; else touch {swapped}; {new}; fi;; *) printf 'attempted\\n' >> {attempts}; printf 'syntax error\\n' >&2; exit 1;; esac",
            swapped = shell_quote(swapped.as_os_str()),
            old = probe_report("3.2a"),
            new = probe_report("3.7d"),
            attempts = shell_quote(attempts.as_os_str()),
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let first = server
        .cmd(Command::new("set-buffer").arg("-b").arg("fenced").arg("x"))
        .await
        .expect("the first result does not prove whether effects ran");
    assert!(!first.success());
    let next = server
        .cmd(Command::new("set-buffer").arg("next"))
        .await
        .expect_err("a fresh admission checks the replacement floor");
    assert_unsupported(&next, "3.2a");
    assert_eq!(
        std::fs::read_to_string(attempts).expect("attempt log"),
        "attempted\n"
    );
    server.shutdown().await.expect("client shuts down");
}

/// Diagnostic text must not launch another client or reset submission provenance.
#[tokio::test]
async fn a_fence_failure_does_not_start_a_diagnostic_reprobe() {
    let directory = fixture::directory().expect("owned fixture directory");
    let attempts = directory.path().join("attempts");
    let swapped = directory.path().join("swapped");
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *libtmux-version-*) if [ -e {swapped} ]; then exec sleep 30; else touch {swapped}; {new}; fi;; *) printf 'attempted\\n' >> {attempts}; printf 'syntax error\\n' >&2; exit 1;; esac",
            swapped = shell_quote(swapped.as_os_str()),
            new = probe_report("3.7d"),
            attempts = shell_quote(attempts.as_os_str()),
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .default_timeout(Duration::from_secs(2))
        .build()
        .expect("client configured");
    let result = server
        .cmd(Command::new("set-buffer").arg("-b").arg("fenced").arg("x"))
        .await
        .expect("the failed native result is returned without a second probe");
    assert!(!result.success());
    assert_eq!(
        std::fs::read_to_string(attempts).expect("attempt log"),
        "attempted\n"
    );
    server.shutdown().await.expect("client shuts down");
}

#[tokio::test]
async fn real_tmux_compat_replacement_between_probe_and_dispatch_refuses_effects() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let current = current_binary();
    let supported = TestServer::builder()
        .tmux_executable(&current)
        .start()
        .await
        .expect("supported daemon starts");
    let replacement = TestServer::builder()
        .tmux_executable(&old)
        .start()
        .await
        .expect("replacement daemon starts");
    let directory = fixture::directory().expect("private socket directory");
    let mode = directory
        .path()
        .metadata()
        .expect("socket directory metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o700);
    let active = directory.path().join("active");
    let next = directory.path().join("next");
    symlink(supported.socket_path(), &active).expect("route to the supported daemon");
    symlink(replacement.socket_path(), &next).expect("stage the replacement socket");
    let executable = wrapper(
        directory.path(),
        &format!(
            r#"for arg do
  if [ "$arg" = set-buffer ] && [ -L {next} ]; then
    mv -f {next} {active} || exit 1
    break
  fi
done
exec {tmux} "$@""#,
            next = shell_quote(next.as_os_str()),
            active = shell_quote(active.as_os_str()),
            tmux = shell_quote(current.as_os_str()),
        ),
    );
    let server = Server::builder()
        .socket_path(&active)
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let first = server
        .cmd(
            Command::new("set-buffer")
                .arg("-b")
                .arg("must-not-write")
                .arg("payload"),
        )
        .await
        .expect("the guard returns its native failure without replay claims");
    assert_eq!(
        std::fs::read_link(&active).expect("read dispatch socket"),
        replacement.socket_path(),
    );
    assert!(!first.success());
    assert_eq!(first.stderr().trim_ascii(), b"syntax error");

    let repeated = server
        .cmd(Command::new("set-buffer").arg("must-not-write-either"))
        .await
        .expect_err("a fence refusal invalidates the old cached version");
    assert_unsupported(&repeated, "3.2a");
    let buffers = native(
        &old,
        replacement.socket_path(),
        &[OsStr::new("list-buffers")],
    );
    assert!(buffers.status.success(), "{buffers:?}");
    assert!(
        buffers.stdout.is_empty(),
        "replacement received no buffer effect"
    );
    server.shutdown().await.expect("client shuts down");
    replacement
        .shutdown()
        .await
        .expect("replacement shuts down");
    supported
        .shutdown()
        .await
        .expect("supported daemon shuts down");
}

async fn assert_undated_master_refused(cold: bool) {
    let directory = fixture::directory().expect("owned directory");
    let marker = directory.path().join("effect");
    let endpoint = if cold {
        "printf 'no server running on fixture\\n' >&2; exit 1".to_owned()
    } else {
        probe_report("master")
    };
    let executable = wrapper(
        directory.path(),
        &format!(
            "case \"$*\" in *-V) printf 'tmux master\\n';; *libtmux-version-*) {endpoint};; *) touch {};; esac",
            shell_quote(marker.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    assert_eq!(
        server
            .capabilities()
            .await
            .expect("diagnostic parses master")
            .tmux_version()
            .raw(),
        "master"
    );
    assert_eq!(
        server
            .cmd(Command::new("-V"))
            .await
            .expect("diagnostic remains available")
            .stdout(),
        b"tmux master\n"
    );
    let result = server.cmd(Command::new("new-session").arg("-d")).await;
    let effect = marker.exists();
    server.shutdown().await.expect("client shuts down");
    assert!(!effect, "undated master ran a requested effect");
    let error = result.expect_err("undated master fails the version check");
    assert!(
        matches!(error, Error::UnrecognizedTmuxVersion { .. }),
        "{error:?}"
    );
    assert_eq!(
        error.found_version().expect("found version").raw(),
        "master"
    );
}

#[tokio::test]
async fn strict_version_check_refuses_undated_daemon() {
    assert_undated_master_refused(false).await;
}

#[tokio::test]
async fn strict_version_check_refuses_undated_creating_executable() {
    assert_undated_master_refused(true).await;
}

#[tokio::test]
async fn strict_version_check_does_not_reuse_creating_executable_permission() {
    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let current = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&current)
        .start()
        .await
        .expect("daemon starts");
    let directory = fixture::directory().expect("owned directory");
    let old_mode = directory.path().join("old-mode");
    let startup = directory.path().join("started");
    let config = directory.path().join("tmux.conf");
    std::fs::write(
        &config,
        format!("run-shell \"touch {}\"\n", shell_quote(startup.as_os_str())),
    )
    .expect("startup witness configured");
    let executable = wrapper(
        directory.path(),
        &format!(
            "if [ -e {} ]; then exec {} \"$@\"; else exec {} \"$@\"; fi",
            shell_quote(old_mode.as_os_str()),
            shell_quote(old.as_os_str()),
            shell_quote(current.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .config_file(&config)
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let warm = server
        .cmd(
            Command::new("display-message")
                .arg("-p")
                .arg("--")
                .arg("warm"),
        )
        .await
        .expect("supported client warms the version cache");
    assert!(warm.success(), "{warm:?}");
    assert!(
        native(&current, guard.socket_path(), &[OsStr::new("kill-server")])
            .status
            .success()
    );
    wait_until_gone(&current, guard.socket_path());
    std::fs::write(&old_mode, "old").expect("configured executable changes");
    let first = server.new_session("must-not-start").await;
    let second = server.new_session("still-must-not-start").await;
    let started = startup.exists();
    let _ = native(&old, guard.socket_path(), &[OsStr::new("kill-server")]);
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
    assert!(
        !started,
        "cached permission started the swapped old executable"
    );
    let first = first.expect_err("a stale live observation cannot start the missing daemon");
    assert_eq!(first.operation_effect(), Some(Effect::Unknown));
    assert!(!first.is_transient());
    assert_not_submitted_unsupported(
        &second.expect_err("next explicit call freshly checks old executable"),
        "3.2a",
    );
}

#[tokio::test]
async fn strict_version_check_supports_explicit_restarts_on_a_warmed_handle() {
    let current = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&current)
        .start()
        .await
        .expect("daemon starts");
    let server = Server::builder()
        .socket_path(guard.socket_path())
        .config_file("/dev/null")
        .tmux_executable(&current)
        .build()
        .expect("client configured");
    server
        .new_session("original")
        .await
        .expect("the version cache warms");
    server.kill().await.expect("owned kill succeeds");
    wait_until_gone(&current, guard.socket_path());
    let owned_restart = server.new_session("after-owned-kill").await;
    let _ = native(&current, guard.socket_path(), &[OsStr::new("kill-server")]);
    wait_until_gone(&current, guard.socket_path());
    let disappeared = server.new_session("disappeared").await;
    let explicit_restart = server.new_session("after-disappearance").await;
    let _ = native(&current, guard.socket_path(), &[OsStr::new("kill-server")]);
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
    assert!(owned_restart.is_ok(), "{owned_restart:?}");
    let disappeared = disappeared.expect_err("a stale live observation cannot restart the daemon");
    assert_eq!(disappeared.operation_effect(), Some(Effect::Unknown));
    assert!(!disappeared.is_transient());
    assert!(explicit_restart.is_ok(), "{explicit_restart:?}");
}

async fn stop_cold_daemon(binary: &Path, socket: &Path) {
    use libtmux::tokio::test::retry_until;
    use rustix::io::Errno;
    use rustix::process::{Pid, test_kill_process};

    let identity = native(
        binary,
        socket,
        &["-N", "display-message", "-p", "#{pid}"].map(OsStr::new),
    );
    assert!(
        identity.status.success(),
        "could not read daemon PID at {} via {} ({})",
        socket.display(),
        binary.display(),
        String::from_utf8_lossy(&identity.stderr).trim_end()
    );
    let pid = std::str::from_utf8(&identity.stdout)
        .ok()
        .and_then(|stdout| stdout.trim().parse().ok())
        .and_then(Pid::from_raw)
        .expect("positive tmux daemon PID");
    let killed = native(binary, socket, &["-N", "kill-server"].map(OsStr::new));
    assert!(
        killed.status.success(),
        "kill-server at {} via {} returned {} ({})",
        socket.display(),
        binary.display(),
        killed.status,
        String::from_utf8_lossy(&killed.stderr).trim_end()
    );
    // The detached daemon's parent collects its exit status.
    let reaped = retry_until(Duration::from_secs(5), async || {
        test_kill_process(pid) == Err(Errno::SRCH)
    })
    .await;
    assert!(
        reaped.is_ok(),
        "timed out waiting for tmux daemon {pid} at {} to be reaped ({reaped:?})",
        socket.display(),
    );
}

async fn assert_fresh_start_after_cold_metadata(swap: bool) {
    let Some(old) = optional_binary("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    let current = current_binary();
    let mut directory = fixture::directory().expect("owned directory");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(directory.path())
                .expect("private socket directory metadata")
                .permissions(),
        ) & 0o7777,
        0o700,
    );
    let socket = directory.path().join("s");
    let old_mode = directory.path().join("old-mode");
    let startup = directory.path().join("started");
    let config = directory.path().join("tmux.conf");
    std::fs::write(
        &config,
        format!("run-shell \"touch {}\"\n", shell_quote(startup.as_os_str())),
    )
    .expect("startup witness configured");
    let executable = wrapper(
        directory.path(),
        &format!(
            "if [ -e {} ]; then exec {} \"$@\"; else exec {} \"$@\"; fi",
            shell_quote(old_mode.as_os_str()),
            shell_quote(old.as_os_str()),
            shell_quote(current.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(&socket)
        .config_file(&config)
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    server
        .validate_layouts(std::iter::empty())
        .await
        .expect("cold metadata preflight succeeds");
    if swap {
        std::fs::write(&old_mode, "old").expect("executable changes after preflight");
    }
    // Keep the socket reachable if teardown fails.
    directory.disable_cleanup(true);
    let result = server.new_session("freshly-checked").await;
    let shutdown = server.shutdown().await;
    let started = startup.exists();
    let socket_created = socket.try_exists().expect("inspect the fixture socket");
    if socket_created {
        let binary = if swap { &old } else { &current };
        stop_cold_daemon(binary, &socket).await;
    }
    directory.close().expect("remove the fixture directory");
    shutdown.expect("client shuts down");
    if swap {
        assert!(!socket_created, "the swapped executable started a daemon");
        assert!(!started, "cold metadata granted stale creating permission");
        assert_not_submitted_unsupported(
            &result.expect_err("creating executable is freshly checked"),
            "3.2a",
        );
    } else {
        assert!(result.is_ok(), "{result:?}");
        assert!(started, "fresh supported startup ran its configuration");
        assert!(socket_created, "fresh startup created a socket");
    }
}

#[tokio::test]
async fn strict_version_check_cold_metadata_cannot_qualify_a_changed_executable() {
    assert_fresh_start_after_cold_metadata(true).await;
}

#[tokio::test]
async fn strict_version_check_cold_metadata_preserves_the_first_explicit_start() {
    assert_fresh_start_after_cold_metadata(false).await;
}

#[tokio::test]
async fn strict_probe_program_prefixes_refuse_unrelated_reports_before_effects() {
    for cold in [false, true] {
        let directory = fixture::directory().expect("owned fixture");
        let marker = directory.path().join("effect");
        let endpoint = if cold {
            "printf 'no server running on missing\\n' >&2; exit 1".to_owned()
        } else {
            "printf 'unrelated 3.7d\\n'".to_owned()
        };
        let executable = wrapper(
            directory.path(),
            &format!(
                "case \"$*\" in *-V) printf 'unrelated 3.7d\\n';; *libtmux-version-*) {endpoint};; *) touch {};; esac",
                shell_quote(marker.as_os_str())
            ),
        );
        let server = Server::builder()
            .socket_path(directory.path().join("s"))
            .tmux_executable(executable)
            .build()
            .expect("client");
        assert_eq!(
            server
                .capabilities()
                .await
                .expect("diagnostic framing remains available")
                .tmux_version()
                .raw(),
            "3.7d"
        );
        let result = server.cmd(Command::new("new-session").arg("-d")).await;
        assert!(
            !marker.exists(),
            "unrelated program report ran effects; cold={cold}"
        );
        assert!(
            matches!(result, Err(Error::InvalidVersionOutput { .. })),
            "unrelated prefix fails the version check; cold={cold}"
        );
        server.shutdown().await.expect("client closes");
    }
}

#[tokio::test]
async fn strict_probe_accepts_the_actual_3_3a_creating_executable_basename() {
    let Some(minimum) = optional_binary("LIBTMUX_TEST_MINIMUM_TMUX") else {
        return;
    };
    let directory = fixture::directory().expect("owned fixture");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(directory.path()).unwrap().permissions(),
        ) & 0o7777,
        0o700,
    );
    let renamed = directory.path().join("renamed-tmux");
    std::os::unix::fs::symlink(minimum, &renamed).expect("native executable symlink");
    let report = ProcessCommand::new(&renamed)
        .arg("-V")
        .output()
        .expect("native diagnostic");
    assert_eq!(
        report.stdout, b"renamed-tmux 3.3a\n",
        "native3.3a prints argv0 basename"
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .config_file("/dev/null")
        .tmux_executable(&renamed)
        .build()
        .expect("client");
    let result = async {
        server.new_session("qualified").await?;
        assert_eq!(server.sessions().await?.len(), 1);
        Ok::<_, Error>(())
    }
    .await;
    let _ = server.kill().await;
    server.shutdown().await.expect("client closes");
    result.expect("renamed supported executable can explicitly start its daemon");
}

fn hook_marker(binary: &Path, socket: &Path, name: &str) -> String {
    let output = native(
        binary,
        socket,
        &[
            OsStr::new("show-options"),
            OsStr::new("-gqv"),
            OsStr::new(name),
        ],
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn reset_hook_marker(binary: &Path, socket: &Path, name: &str) {
    native(
        binary,
        socket,
        &[
            OsStr::new("set-option"),
            OsStr::new("-g"),
            OsStr::new(name),
            OsStr::new(""),
        ],
    );
}

/// The probe that checks a daemon must not have effects of its own.
/// `display-message` fires `after-display-message` on every release, so a
/// hook configured by the daemon's owner ran before the version check had decided
/// anything.
#[tokio::test]
async fn version_check_probe_fires_no_user_hook() {
    let binary = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .expect("daemon starts");
    let socket = guard.socket_path();
    // Hooks resolve against a session; a bare server runs none of them.
    assert!(
        native(
            &binary,
            socket,
            &[
                OsStr::new("new-session"),
                OsStr::new("-d"),
                OsStr::new("-s"),
                OsStr::new("hooked"),
                OsStr::new("sh"),
            ],
        )
        .status
        .success()
    );
    let set = |event: &str, option: &str| {
        native(
            &binary,
            socket,
            &[
                OsStr::new("set-hook"),
                OsStr::new("-g"),
                OsStr::new(event),
                OsStr::new(&format!("set-option -g {option} fired")),
            ],
        )
        .status
        .success()
    };
    assert!(
        set("after-display-message", "@after_display_message"),
        "after-display-message exists on every supported release"
    );
    // `command-error` arrived in tmux 3.5; older releases refuse the hook.
    let has_command_error = set("command-error", "@command_error");
    // Controls: each hook is live, so an empty marker below means the probe
    // did not fire it rather than that the hook never worked.
    native(
        &binary,
        socket,
        &[
            OsStr::new("display-message"),
            OsStr::new("-p"),
            OsStr::new("x"),
        ],
    );
    assert_eq!(
        hook_marker(&binary, socket, "@after_display_message"),
        "fired",
        "control: display-message fires its hook"
    );
    reset_hook_marker(&binary, socket, "@after_display_message");
    if has_command_error {
        native(
            &binary,
            socket,
            &[
                OsStr::new("kill-session"),
                OsStr::new("-t"),
                OsStr::new("=absent"),
            ],
        );
        assert_eq!(
            hook_marker(&binary, socket, "@command_error"),
            "fired",
            "control: a failing command fires command-error"
        );
        reset_hook_marker(&binary, socket, "@command_error");
    }

    // A fresh client handle has no cached version, so this dispatch runs the
    // endpoint probe.
    let server = Server::builder()
        .socket_path(socket)
        .tmux_executable(&binary)
        .build()
        .expect("client configured");
    let result = server
        .cmd(Command::new("list-sessions"))
        .await
        .expect("checked dispatch runs");
    assert!(result.success(), "{result:?}");

    assert_eq!(
        hook_marker(&binary, socket, "@after_display_message"),
        "",
        "the version probe must not fire after-display-message"
    );
    if has_command_error {
        assert_eq!(
            hook_marker(&binary, socket, "@command_error"),
            "",
            "the version probe must not fire command-error"
        );
    }
    server.shutdown().await.expect("client shuts down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// The probe is `run-shell` and the request fence is `if-shell`. Neither has
/// an `after-` hook in tmux's table. A release that adds one would fire it
/// from every check, so this fails the day that happens.
#[tokio::test]
async fn the_probe_and_the_fence_have_no_after_hook_to_fire() {
    let binary = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .expect("daemon starts");
    for hook in ["after-run-shell", "after-if-shell"] {
        let set = native(
            &binary,
            guard.socket_path(),
            &[
                OsStr::new("set-hook"),
                OsStr::new("-g"),
                OsStr::new(hook),
                OsStr::new("set-option -g @fired yes"),
            ],
        );
        assert!(
            !set.status.success(),
            "tmux gained {hook}; the version check now fires it: {set:?}"
        );
    }
    guard.shutdown().await.expect("fixture shuts down");
}

#[tokio::test]
async fn environment_parent_lookup_keeps_the_generation_that_supplied_the_pane() {
    use libtmux::tokio::{Session, Window};
    use std::os::unix::fs::symlink;

    let old = TestServer::new().await.expect("old daemon");
    let replacement = TestServer::new().await.expect("replacement daemon");
    let original = old.session("original-parent").await.expect("old session");
    let reused = replacement
        .session("replacement-parent")
        .await
        .expect("replacement session");
    let pane = original.panes().await.expect("old panes").remove(0);
    let other = reused.panes().await.expect("replacement panes").remove(0);
    assert_eq!(pane.id(), other.id());
    assert_eq!(pane.window_id(), other.window_id());
    assert_eq!(original.id(), reused.id());
    assert_ne!(pane.key().generation(), other.key().generation());

    let binary = current_binary();
    let socket = replacement.socket_path();
    for hook in ["after-list-sessions", "after-list-windows", "command-error"] {
        let installed = native(
            &binary,
            socket,
            &["set-hook", "-g", hook, "set-option -g @stale-read fired"].map(OsStr::new),
        );
        assert!(installed.status.success() || hook == "command-error");
    }

    let mut outcomes = Vec::new();
    for lookup_window in [false, true] {
        let directory = fixture::directory().expect("fixture directory");
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(directory.path()).unwrap().permissions(),
            ) & 0o7777,
            0o700,
        );
        let active = directory.path().join("active");
        let next = directory.path().join("next");
        symlink(old.socket_path(), &active).expect("old endpoint");
        symlink(replacement.socket_path(), &next).expect("replacement endpoint");
        let executable = shell_quote(old.server().tmux_executable());
        let wrapper = wrapper(
            directory.path(),
            &format!(
                r#"for arg do
  case "$arg" in list-panes|*' ; list-panes '*) ;; *) continue ;; esac
  if [ -L {next} ]; then
    {executable} "$@" || exit $?
    mv -f {next} {active} || exit 1
    exit 0
  fi
done
exec {executable} "$@""#,
                next = shell_quote(next.as_os_str()),
                active = shell_quote(active.as_os_str()),
            ),
        );
        let server = Server::builder()
            .socket_path(&active)
            .tmux_executable(wrapper)
            .build()
            .expect("client");
        let result = if lookup_window {
            Window::from_env_value(&server, Some(pane.id().as_ref()))
                .await
                .map(|parent| parent.map(|item| item.key().generation()))
        } else {
            Session::from_env_value(&server, Some(pane.id().as_ref()))
                .await
                .map(|parent| parent.map(|item| item.key().generation()))
        };
        assert!(
            !next.exists(),
            "the fixture switched sockets after observing the pane"
        );
        outcomes.push(result);
        server.shutdown().await.expect("client closes");
    }
    assert_eq!(hook_marker(&binary, socket, "@stale-read"), "");
    assert!(
        outcomes.iter().all(|result| matches!(result,
            Err(Error::ServerGenerationChanged { expected, found })
                if *expected == pane.key().generation() && *found == other.key().generation()
        )),
        "a replacement daemon reused the session and window IDs: {outcomes:?}"
    );
    old.shutdown().await.expect("old daemon stops");
    replacement
        .shutdown()
        .await
        .expect("replacement daemon stops");
}

#[tokio::test]
async fn reused_ids_on_a_restarted_daemon_make_distinct_handles() {
    let binary = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .unwrap();
    let first = guard.server().new_session("original").await.unwrap();
    let mut old_session = guard.server().inspect_session(&first).await.unwrap();
    let old_pane = guard
        .server()
        .pane_by_id(&first.pane().id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old_session.key(), &first.session_key());
    assert_eq!(old_pane.key(), first.pane());

    assert!(
        native(&binary, guard.socket_path(), &[OsStr::new("kill-server")])
            .status
            .success()
    );
    wait_until_gone(&binary, guard.socket_path());
    let start = ["new-session", "-d", "-s", "replacement", "sleep 30"].map(OsStr::new);
    assert!(
        native(&binary, guard.socket_path(), &start)
            .status
            .success()
    );
    let server = Server::builder()
        .tmux_executable(&binary)
        .socket_path(guard.socket_path())
        .build()
        .unwrap();
    let current = server
        .session_by_id(old_session.id())
        .await
        .unwrap()
        .unwrap();
    let pane = server.pane_by_id(old_pane.id()).await.unwrap().unwrap();
    assert_eq!(old_session.id(), current.id());
    assert_eq!(old_pane.id(), pane.id());
    assert_ne!(old_session, current);
    assert_ne!(old_pane, pane);

    let stale = server.pane_by_key(old_pane.key()).await;
    assert!(
        matches!(stale, Err(Error::ServerGenerationChanged { expected, found })
            if expected == old_pane.key().generation() && found == pane.key().generation()),
        "the stale key must not resolve to the replacement pane: {stale:?}"
    );
    assert_eq!(
        server.pane_by_key(pane.key()).await.unwrap().unwrap().key(),
        pane.key()
    );

    #[cfg(feature = "control-mode")]
    if server
        .daemon_version()
        .await
        .unwrap()
        .managed_control_eligible(true)
    {
        let result = server
            .try_with_routed_control(&first.session_key(), async |_| Ok::<(), ()>(()))
            .await;
        assert!(
            matches!(
                result,
                Err(libtmux::tokio::ScopeError::Creation(
                    Error::ServerGenerationChanged { .. }
                ))
            ),
            "{result:?}"
        );
        assert!(server.clients().await.unwrap().is_empty());
    }

    let window = current.active_window().await.unwrap().unwrap();
    assert!(matches!(
        window.link_to(&old_session, Some(7)).await,
        Err(Error::ServerGenerationChanged { .. })
    ));
    assert!(old_session.rename("overwritten").await.is_err());
    assert_eq!(
        current.refreshed().await.unwrap().name().as_bytes(),
        b"replacement"
    );
    current.kill().await.unwrap();
    server.shutdown().await.unwrap();
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn releasing_a_channel_scope_leaves_the_replacement_daemons_lock_held() {
    let binary = current_binary();
    let guard = TestServer::builder()
        .tmux_executable(&binary)
        .start()
        .await
        .unwrap();
    guard.session("original").await.unwrap();
    let socket = guard.socket_path();
    let result = guard
        .server()
        .try_with_channel_lock("deploy", async |_| {
            assert!(
                native(&binary, socket, &[OsStr::new("kill-server")])
                    .status
                    .success()
            );
            wait_until_gone(&binary, socket);
            let start = ["new-session", "-d", "-s", "replacement", "sleep 30"].map(OsStr::new);
            assert!(native(&binary, socket, &start).status.success());
            let lock = ["-N", "wait-for", "-L", "deploy"].map(OsStr::new);
            assert!(native(&binary, socket, &lock).status.success());
            Ok::<(), Error>(())
        })
        .await;
    let unlock = ["-N", "wait-for", "-U", "deploy"].map(OsStr::new);
    let still_locked = native(&binary, socket, &unlock).status.success();
    let stop = ["-N", "kill-server"].map(OsStr::new);
    assert!(native(&binary, socket, &stop).status.success());
    guard.shutdown().await.unwrap();
    assert!(matches!(
        result,
        Err(libtmux::tokio::ScopeError::Cleanup { .. })
    ));
    assert!(
        still_locked,
        "cleanup must leave the new daemon's lock for its owner"
    );
}

#[tokio::test]
async fn real_tmux_compat_capability_discovery_preserves_mutation_admission() {
    use libtmux::tokio::CapabilitySupport;

    let Some(minimum) = optional_binary("LIBTMUX_TEST_MINIMUM_TMUX") else {
        return;
    };
    let old = TestServer::builder()
        .tmux_executable(&minimum)
        .start()
        .await
        .expect("minimum daemon starts");
    let current = TestServer::new().await.expect("current daemon starts");
    let current_version = current
        .server()
        .daemon_version()
        .await
        .expect("current release");
    if current_version.raw() == "3.3a" {
        old.shutdown().await.expect("minimum daemon closes");
        current.shutdown().await.expect("current daemon closes");
        return;
    }

    let older_client = Server::builder()
        .socket_path(current.socket_path())
        .tmux_executable(minimum)
        .build()
        .expect("older client configured");
    match older_client.daemon_capabilities().await {
        Ok(report) => assert_eq!(
            report.expect("a live endpoint").tmux_version(),
            &current_version
        ),
        Err(error) => assert!(
            matches!(error, Error::VersionProbeFailed { .. }),
            "{error:?}"
        ),
    }
    older_client.shutdown().await.expect("older client closes");

    let directory = fixture::directory().expect("owned alias directory");
    let socket = directory.path().join("s");
    std::fs::hard_link(old.socket_path(), &socket).expect("alias minimum daemon");
    let client = Server::builder()
        .socket_path(&socket)
        .tmux_executable(current_binary())
        .build()
        .expect("newer client configured");
    assert_eq!(
        client.daemon_version().await.expect("old daemon").raw(),
        "3.3a"
    );
    let listing = client
        .cmd(Command::new("list-sessions"))
        .await
        .expect("seed admission");
    assert!(listing.success());
    let report = client
        .daemon_capabilities()
        .await
        .expect("daemon report")
        .expect("a live endpoint");
    assert_eq!(report.tmux_version().raw(), "3.3a");
    assert_eq!(
        report
            .feature("buffer-delete-named")
            .expect("named buffer feature")
            .support(),
        CapabilitySupport::Unavailable
    );
    assert!(matches!(
        client.delete_buffer("absent").await,
        Err(Error::UnsupportedCapability { .. })
    ));

    std::fs::remove_file(&socket).expect("remove owned alias");
    std::fs::hard_link(current.socket_path(), &socket).expect("alias replacement");
    let report = client
        .daemon_capabilities()
        .await
        .expect("replacement report")
        .expect("a live endpoint");
    assert_eq!(report.tmux_version(), &current_version);
    assert_eq!(
        client.daemon_version().await.expect("new daemon"),
        current_version
    );
    let attempted = client.set_buffer(Some(b"must-not-exist"), "payload").await;
    let effect = current.server().buffer("must-not-exist").await;
    client.shutdown().await.expect("newer client closes");
    old.shutdown().await.expect("minimum daemon closes");
    current.shutdown().await.expect("current daemon closes");

    assert!(
        attempted.is_err(),
        "the stale version fence must refuse admission"
    );
    assert!(effect.expect("replacement buffer state").is_none());
}

#[tokio::test]
async fn capability_discovery_avoids_run_shell_and_if_shell_aliases() {
    let guard = TestServer::new().await.expect("private daemon starts");
    let binary = current_binary();
    let socket = guard.socket_path();
    for (option, alias) in [
        (
            "command-alias[998]",
            "run-shell=set-buffer -b discovery-run-alias payload ; run",
        ),
        (
            "command-alias[999]",
            "if-shell=set-buffer -b discovery-if-alias payload ; if",
        ),
    ] {
        assert!(
            native(
                &binary,
                socket,
                &["-N", "set-option", "-s", option, alias].map(OsStr::new)
            )
            .status
            .success()
        );
    }
    let report = guard.server().daemon_capabilities().await;
    let effects = ["discovery-run-alias", "discovery-if-alias"].map(|name| {
        native(
            &binary,
            socket,
            &["-N", "show-buffer", "-b", name].map(OsStr::new),
        )
    });
    for option in ["command-alias[998]", "command-alias[999]"] {
        assert!(
            native(
                &binary,
                socket,
                &["-N", "set-option", "-s", "-u", option].map(OsStr::new)
            )
            .status
            .success()
        );
    }
    guard.shutdown().await.expect("private daemon closes");

    for effect in effects {
        assert!(
            !effect.status.success() && effect.stdout.is_empty(),
            "discovery ran an alias: {effect:?}"
        );
    }
    assert!(report.expect("marked inventory reply").is_some());
}

#[tokio::test]
async fn cancelling_capability_discovery_reaps_its_native_client() {
    let directory = fixture::directory().expect("owned directory");
    let ready = directory.path().join("ready");
    let executable = wrapper(
        directory.path(),
        &format!(
            "printf '%s' \"$$\" > {}; exec sleep 30",
            shell_quote(ready.as_os_str())
        ),
    );
    let server = Server::builder()
        .socket_path(directory.path().join("s"))
        .tmux_executable(executable)
        .build()
        .expect("client configured");
    let caller = server.clone();
    let task = tokio::spawn(async move { caller.daemon_capabilities().await });
    let budget = Duration::from_secs(5);
    let pid = tokio::time::timeout(budget, async {
        loop {
            let contents = std::fs::read_to_string(&ready).unwrap_or_default();
            if let Ok(pid) = contents.parse::<i32>() {
                break rustix::process::Pid::from_raw(pid).expect("positive PID");
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the native client starts");
    task.abort();
    assert!(task.await.expect_err("caller cancelled").is_cancelled());
    libtmux::tokio::test::retry_until(budget, async || {
        rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
    })
    .await
    .expect("cancelled native client is reaped before shutdown");
    server.shutdown().await.expect("the client closes");
}
