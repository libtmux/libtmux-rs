use super::*;

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::Write as _;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::{Command, Stdio};

const FRAME_PREFIX: &str = "__LIBTMUX_MCP_DONE_";

#[test]
fn failed_pane_lookup_preserves_the_stream_error_and_child_cleanup() {
    let stream = || Error::ControlGap {
        dropped: 2,
        included_pause: true,
    };
    let lookup = || Error::ServerGone {
        command: "list-panes",
        kind: libtmux::tokio::ServerGoneKind::Stopped,
    };
    let is_stream = |error: &Error| matches!(error, Error::ControlGap { dropped: 2, .. });

    assert!(is_stream(&with_lookup_cleanup(stream(), lookup())));

    let failed = Error::OperationAndCleanup {
        primary: Box::new(lookup()),
        cleanup: Box::new(Error::ControlGap {
            dropped: 7,
            included_pause: false,
        }),
    };
    assert!(matches!(
        with_lookup_cleanup(stream(), failed),
        Error::OperationAndCleanup { primary, cleanup }
            if is_stream(&primary) && matches!(*cleanup, Error::ControlGap { dropped: 7, .. })
    ));

    let pending = Error::OperationCleanupPending {
        source: Box::new(lookup()),
    };
    assert!(matches!(
        with_lookup_cleanup(stream(), pending),
        Error::OperationCleanupPending { source } if is_stream(&source)
    ));
}

struct NativeFrameFixture {
    root: std::path::PathBuf,
    socket: std::path::PathBuf,
    executable: OsString,
}

impl NativeFrameFixture {
    fn new() -> Self {
        let executable = std::env::var_os("LIBTMUX_TEST_TMUX").unwrap_or_else(|| "tmux".into());
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).expect("fixture entropy");
        let root = Path::new("/tmp/libtmux-rs-test").join(format!(
            "frame-generation-{}-{:032x}",
            std::process::id(),
            u128::from_be_bytes(random)
        ));
        std::fs::create_dir_all(root.parent().expect("fixture parent"))
            .expect("fixture parent exists");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .expect("fixture owns a fresh directory");
        let fixture = Self {
            socket: root.join("s"),
            root,
            executable,
        };
        assert_eq!(
            std::fs::metadata(&fixture.root)
                .expect("socket directory metadata")
                .permissions()
                .mode()
                & 0o7777,
            0o700,
        );
        fixture
    }
}

impl Drop for NativeFrameFixture {
    fn drop(&mut self) {
        let _ = Command::new(&self.executable)
            .arg("-N")
            .arg("-S")
            .arg(&self.socket)
            .arg("kill-server")
            .output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `kill` returns while the daemon is still exiting; a client that starts the
/// replacement in that window fails with `server exited unexpectedly`.
fn wait_until_gone(binary: &OsStr, socket: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let probe = Command::new(binary)
            .arg("-N")
            .arg("-S")
            .arg(socket)
            .arg("list-sessions")
            .output()
            .expect("exit probe starts");
        let stderr = String::from_utf8_lossy(&probe.stderr);
        if stderr.contains("no server running") || stderr.contains("error connecting") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "original daemon still answering: {stderr}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

async fn native_frame_generation_case(replacement: Option<OsString>) {
    let fixture = NativeFrameFixture::new();
    let server = libtmux::tokio::Server::builder()
        .socket_path(&fixture.socket)
        .tmux_executable(&fixture.executable)
        .config_file("/dev/null")
        .build()
        .expect("server handle");
    server
        .new_session(libtmux::tokio::NewSession::new("original").command("exec sleep 60"))
        .await
        .expect("original daemon starts");
    let generation = server.generation().await.expect("checked generation");
    let replaced = replacement.is_some();
    if let Some(binary) = replacement {
        server.kill().await.expect("original daemon ends");
        wait_until_gone(&binary, &fixture.socket);
        let started = Command::new(&binary)
            .arg("-S")
            .arg(&fixture.socket)
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "replacement"])
            .arg("exec sleep 60")
            .output()
            .expect("replacement client starts");
        assert!(
            started.status.success(),
            "replacement starts: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        let identity = Command::new(&binary)
            .arg("-N")
            .arg("-S")
            .arg(&fixture.socket)
            .args(["display-message", "-p", "#{pid}"])
            .output()
            .expect("replacement identity");
        assert!(identity.status.success());
        assert_ne!(
            String::from_utf8_lossy(&identity.stdout).trim(),
            generation.pid().to_string(),
            "the owned replacement has a different daemon process"
        );
    }
    let marker = fixture.root.join("forbidden-user-job");
    let mut command = OsString::from("printf executed > ");
    command.push(quote_shell_word(marker.as_os_str()));
    let nonce = format!("nativegeneration{}", std::process::id());
    let payload = render_payload(
        &fixture.executable,
        &fixture.socket,
        &generation.to_string(),
        &nonce,
        b"sh",
        &command,
        false,
    );
    let mut child = Command::new("/bin/sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("frame shell starts");
    child
        .stdin
        .take()
        .expect("frame stdin")
        .write_all(payload.as_bytes())
        .expect("actual generated frame is written");
    let output = child.wait_with_output().expect("frame completes");
    let job_ran = marker.exists();
    server.shutdown().await.expect("executor shuts down");
    drop(fixture);

    assert_eq!(
        job_ran,
        !replaced,
        "replacement={replaced}; stdout={:?}; stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        find(
            &output.stdout,
            format!("__LIBTMUX_MCP_DONE_{nonce}__:BEGIN").as_bytes()
        )
        .is_some(),
        !replaced,
        "only the checked generation may acknowledge the opening frame"
    );
    if replaced {
        assert!(output.stdout.is_empty(), "no helper reports success");
        assert!(
            find(
                &output.stderr,
                format!("unknown command: libtmux-mcp-generation-changed-{nonce}").as_bytes()
            )
            .is_some(),
            "native queue guard rejected the replacement"
        );
    }
}

/// Read the variable that gates a real-tmux case.
///
/// A lane lists the variables it provides in `LIBTMUX_REQUIRE_NATIVE`,
/// comma-separated. A case gated on a listed variable that is unset or empty
/// fails, so a lane whose setup did not export it cannot pass by skipping.
fn gated(variable: &str) -> Option<OsString> {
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

#[tokio::test]
async fn native_frame_generation_accepts_the_checked_daemon() {
    native_frame_generation_case(None).await;
}

#[tokio::test]
async fn native_frame_generation_refuses_an_older_replacement_before_the_user_job() {
    let Some(binary) = gated("LIBTMUX_TEST_UNSUPPORTED_TMUX") else {
        return;
    };
    native_frame_generation_case(Some(binary)).await;
}

#[tokio::test]
async fn native_frame_generation_refuses_a_same_version_replacement_before_the_user_job() {
    let binary = std::env::var_os("LIBTMUX_TEST_TMUX").unwrap_or_else(|| "tmux".into());
    native_frame_generation_case(Some(binary)).await;
}

#[test]
fn finding_a_needle_reports_where_it_starts() {
    assert_eq!(find(b"abcdef", b"cd"), Some(2));
    assert_eq!(find(b"abcdef", b"xy"), None);
    assert_eq!(find(b"ab", b"abcdef"), None);
    assert_eq!(find(b"abc", b""), None);
}

#[test]
fn shell_words_preserve_raw_bytes_and_split_apostrophes() {
    for (input, expected) in [
        (b"".as_slice(), b"''".as_slice()),
        (b"plain", b"'plain'"),
        (b"a'b", b"'a'\\''b'"),
        (b"line\n\xff", b"'line\n\xff'"),
    ] {
        let input = OsString::from_vec(input.to_vec());
        assert_eq!(quote_shell_word(&input).as_bytes(), expected);
    }
}

#[test]
fn route_words_reject_only_ascii_terminal_control_bytes() {
    for byte in 0_u8..=u8::MAX {
        let value = OsString::from_vec(vec![b'x', byte]);
        assert_eq!(
            route_path_is_terminal_safe(&value),
            !(byte <= 0x1f || byte == 0x7f),
            "byte {byte:#04x}"
        );
    }
}

#[test]
fn terminal_control_routes_fail_before_entropy() {
    for (executable, socket) in [
        (
            OsString::from_vec(b"tmux-\x03".to_vec()),
            OsString::from("s"),
        ),
        (
            OsString::from("tmux"),
            OsString::from_vec(b"s-\x03".to_vec()),
        ),
    ] {
        let mut entropy_called = false;
        let error = frame_with_random(
            &executable,
            Path::new(&socket),
            "pid 123 started 456",
            b"sh",
            OsStr::new("true"),
            false,
            |bytes| {
                entropy_called = true;
                bytes.fill(0);
                Ok(())
            },
        )
        .err()
        .unwrap_or_else(|| unreachable!("terminal control must stop framing"));

        assert!(matches!(error, FrameError::TerminalControl));
        assert!(!entropy_called, "route validation precedes frame creation");
    }
}

#[test]
fn rendered_frame_is_raw_variable_free_and_posix_syntax() {
    let executable = OsString::from_vec(b"/tmp/tmux-'\xff".to_vec());
    let socket = OsString::from_vec(b"/tmp/socket-'\xfe".to_vec());
    let payload = render_payload(
        &executable,
        Path::new(&socket),
        "pid 123 started 456",
        "nonce",
        b"sh",
        OsStr::new("printf body # trailing comment"),
        false,
    );
    let bytes = payload.as_bytes();

    assert_eq!(
        find(bytes, executable.as_bytes()),
        None,
        "raw paths are shell quoted"
    );
    assert_eq!(
        bytes
            .windows(b"run-shell".len())
            .filter(|w| *w == b"run-shell")
            .count(),
        0
    );
    assert_eq!(
        bytes
            .windows(b"display-message".len())
            .filter(|w| *w == b"display-message")
            .count(),
        16
    );
    assert_eq!(find(bytes, b"__LIBTMUX_MCP_DONE_nonce__"), None);
    assert_eq!(
        bytes
            .windows(b"\\set -x\n".len())
            .filter(|w| *w == b"\\set -x\n")
            .count(),
        2
    );
    for forbidden in [
        b"__tmux_mcp".as_slice(),
        b"/usr/bin/printf",
        b"command printf",
    ] {
        assert_eq!(find(bytes, forbidden), None, "forbidden bookkeeping token");
    }
    assert!(
        find(bytes, b"'\\''").is_some(),
        "apostrophes are split without loss"
    );
    assert!(find(bytes, b"# trailing comment'").is_some());

    let mut child = Command::new("/bin/sh")
        .arg("-n")
        .stdin(Stdio::piped())
        .spawn()
        .expect("POSIX shell starts");
    child
        .stdin
        .take()
        .expect("syntax checker stdin")
        .write_all(bytes)
        .expect("payload is written");
    assert!(child.wait().expect("syntax checker exits").success());
}

#[test]
fn rendered_frame_matches_the_exact_four_branch_snapshot() {
    let actual = render_payload(
        OsStr::new("/tmp/tmux"),
        Path::new("/tmp/socket"),
        "pid 123 started 456",
        "nonce",
        b"sh",
        OsStr::new("printf body # trailing comment"),
        false,
    );
    let separator = r"( \exec '/tmp/tmux' -N -S '/tmp/socket' if-shell -F '#{==:pid #{pid} started #{start_time},pid 123 started 456}' '' 'libtmux-mcp-generation-changed-nonce' ';' display-message -p '' )";
    let opening = r"( \exec '/tmp/tmux' -N -S '/tmp/socket' if-shell -F '#{==:pid #{pid} started #{start_time},pid 123 started 456}' '' 'libtmux-mcp-generation-changed-nonce' ';' display-message -p '__LIBTMUX_MCP_DONE_''nonce''__:BEGIN' )";
    let closing = r#"( \exec '/tmp/tmux' -N -S '/tmp/socket' if-shell -F '#{==:pid #{pid} started #{start_time},pid 123 started 456}' '' 'libtmux-mcp-generation-changed-nonce' ';' display-message -p '__LIBTMUX_MCP_DONE_''nonce''__:'"$1" )"#;
    let expected = format!(
        r#"(
case $- in
*x*)
\set +x
case $- in
*e*)
\set +e
\trap : INT QUIT
if {separator} && {opening}; then
( \trap - INT QUIT; \set -e; \eval '\set -x
printf body # trailing comment' )
\set -- "$?"
{separator}
{closing}
fi
;;
*)
\set +e
\trap : INT QUIT
if {separator} && {opening}; then
( \trap - INT QUIT; \set +e; \eval '\set -x
printf body # trailing comment' )
\set -- "$?"
{separator}
{closing}
fi
;;
esac
;;
*)
case $- in
*e*)
\set +e
\trap : INT QUIT
if {separator} && {opening}; then
( \trap - INT QUIT; \set -e; \eval 'printf body # trailing comment' )
\set -- "$?"
{separator}
{closing}
fi
;;
*)
\set +e
\trap : INT QUIT
if {separator} && {opening}; then
( \trap - INT QUIT; \set +e; \eval 'printf body # trailing comment' )
\set -- "$?"
{separator}
{closing}
fi
;;
esac
;;
esac
)"#
    );

    assert_eq!(actual.as_bytes(), expected.as_bytes());
    assert_eq!(
        actual,
        render_payload(
            OsStr::new("/tmp/tmux"),
            Path::new("/tmp/socket"),
            "pid 123 started 456",
            "nonce",
            b"dash",
            OsStr::new("printf body # trailing comment"),
            false,
        ),
        "dash retains the original POSIX frame"
    );
}

#[test]
fn trap_capture_is_bounded_and_preserves_foreign_descriptors() {
    for (shell, flags) in [
        ("/bin/bash", ["--noprofile", "--norc"].as_slice()),
        ("/bin/zsh", ["-f"].as_slice()),
    ] {
        if !Path::new(shell).is_file() {
            continue;
        }
        let shell_name = shell.rsplit('/').next().unwrap_or("shell");
        for (index, (case, action, expected_status, fd8_open)) in [
            ("ordinary", ": # quoted\n:".to_owned(), 0, false),
            (
                "oversized",
                format!(
                    "__libtmux_mcp_large='{}'",
                    "x".repeat(TRAP_DECLARATION_LIMIT + 16)
                ),
                125,
                false,
            ),
            ("occupied", ": # occupied".to_owned(), 125, true),
        ]
        .into_iter()
        .enumerate()
        {
            let nonce = format!("unit{}{}{}", std::process::id(), shell_name, index);
            let capture = inherited_trap_capture(shell_name.as_bytes(), &nonce)
                .unwrap_or_else(|| unreachable!("tested shells capture traps"));
            let mut script = String::new();
            // The capture refuses to run when descriptor 8 or 9 is already
            // open, so it never clobbers one it did not open -- which the
            // `occupied` case below asserts deliberately. That makes an
            // inherited descriptor indistinguishable from a real failure, and
            // this binary runs its tests in parallel with each opening tmux
            // sockets, so whether 8 and 9 are free in the child is a property
            // of the harness rather than of the capture. Close them first and
            // the precondition belongs to the test.
            script.push_str("exec 8>&- 9>&-; ");
            if fd8_open {
                script.push_str("exec 8>/dev/null; ");
            }
            script.push_str("trap ");
            script.push_str(&quote_shell_word(OsStr::new(&action)).to_string_lossy());
            script.push_str(" DEBUG; ");
            script.push_str(std::str::from_utf8(&capture.setup).expect("capture setup is ASCII"));
            // Report the status and any temporary file still on disk. The
            // capture degrades to 125 for every reason it can fail, so a bare
            // exit code says only that something did -- and this failed once
            // on the macOS lane and then passed, which is the case that needs
            // to explain itself.
            let _ = write!(
                script,
                "[ \"${}\" -eq {expected_status} ] || {{ printf 'status=%s leftover=%s\\n' \
                 \"${}\" \"$(echo /tmp/libtmux-mcp-traps-{nonce}.??????)\" >&2; exit 80; }}; ",
                capture.status, capture.status
            );
            script.push_str(if fd8_open {
                "( : >&8 ) 2>/dev/null || exit 81; "
            } else {
                "! ( : >&8 ) 2>/dev/null || exit 81; "
            });
            script
                .push_str("! ( : <&9 ) 2>/dev/null || exit 82; ! ( : >&9 ) 2>/dev/null || exit 83");

            let output = Command::new(shell)
                .args(flags)
                .arg("-c")
                .arg(script)
                .output()
                .unwrap_or_else(|error| panic!("{shell_name}/{case} starts: {error}"));
            if !output.status.success() {
                // The capture answers 125 for every reason it can fail, and a
                // successful one also leaves no temporary file, so neither the
                // status nor the leftovers separate the causes. Ask the
                // machine directly, and only when something already failed.
                // This runs on a lane the author cannot reach, so the failure
                // has to arrive already diagnosed.
                let probe = Command::new("/bin/sh")
                    .arg("-c")
                    .arg(
                        "printf 'shell=%s\\n' \"$($0 --version 2>&1 | head -1)\"; \
                         probe=$(/usr/bin/mktemp /tmp/libtmux-mcp-probe.XXXXXX 2>&1) \
                           && printf 'mktemp=ok:%s\\n' \"$probe\" \
                           || printf 'mktemp=fail:%s\\n' \"$probe\"; \
                         [ -f \"$probe\" ] && printf 'created=yes\\n' || printf 'created=no\\n'; \
                         /bin/rm -f \"$probe\"; \
                         printf abc | LC_ALL=C /usr/bin/head -c 2 >/dev/null 2>&1 \
                           && printf 'head_c=ok\\n' || printf 'head_c=unsupported\\n'; \
                         printf 'tmp=%s\\n' \"$(cd /tmp && pwd -P)\"",
                    )
                    .arg(shell)
                    .output()
                    .map_or_else(
                        |error| format!("probe did not run: {error}"),
                        |probe| String::from_utf8_lossy(&probe.stdout).into_owned(),
                    );
                panic!(
                    "{shell_name}/{case}: status={:?}, stdout={:?}, stderr={:?}, probe={probe:?}",
                    output.status.code(),
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            let prefix = format!("libtmux-mcp-traps-{nonce}.");
            assert!(
                std::fs::read_dir("/tmp")
                    .expect("temporary directory is readable")
                    .all(|entry| !entry
                        .expect("temporary entry is readable")
                        .file_name()
                        .to_string_lossy()
                        .starts_with(&prefix)),
                "{shell_name}/{case} left a trap-capture file"
            );
        }
    }
}

#[test]
fn random_frames_retry_source_collisions_with_128_bit_nonces() {
    let collision = format!("{FRAME_PREFIX}{}__", "00".repeat(16));
    let mut calls = 0;
    let frame = frame_with_random(
        OsStr::new("/tmp/tmux"),
        Path::new("/tmp/socket"),
        "pid 123 started 456",
        b"sh",
        OsStr::new(&collision),
        false,
        |bytes| {
            bytes.fill(if calls == 0 { 0 } else { 0x11 });
            calls += 1;
            Ok(())
        },
    )
    .unwrap_or_else(|_| unreachable!("the second nonce is collision-free"));

    assert_eq!(calls, 2);
    let marker_len = FRAME_PREFIX.len() + 32 + 2;
    assert_eq!(frame.opened.len(), marker_len + ":BEGIN".len());
    assert_eq!(
        find(frame.payload.as_bytes(), &frame.opened[..marker_len]),
        None
    );
}

#[test]
fn random_frame_entropy_failure_is_preflight_failure() {
    let error = frame_with_random(
        OsStr::new("/tmp/tmux"),
        Path::new("/tmp/socket"),
        "pid 123 started 456",
        b"sh",
        OsStr::new("true"),
        false,
        |_| Err(getrandom::Error::UNSUPPORTED),
    )
    .err()
    .unwrap_or_else(|| unreachable!("entropy failure must stop framing"));

    assert!(matches!(error, FrameError::Entropy));
}

#[test]
fn repeated_random_marker_collisions_are_bounded() {
    let collision = format!("{FRAME_PREFIX}{}__", "00".repeat(16));
    let mut calls = 0;
    let error = frame_with_random(
        OsStr::new("/tmp/tmux"),
        Path::new("/tmp/socket"),
        "pid 123 started 456",
        b"sh",
        OsStr::new(&collision),
        false,
        |bytes| {
            bytes.fill(0);
            calls += 1;
            Ok(())
        },
    )
    .err()
    .unwrap_or_else(|| unreachable!("every candidate collides"));

    assert!(matches!(error, FrameError::Collisions));
    assert_eq!(calls, 32);
}

#[test]
fn a_literal_pattern_is_not_a_regular_expression() {
    let patterns = Patterns::compile(&["a.c".to_owned()], false, true)
        .unwrap_or_else(|_| unreachable!("a literal always compiles"));

    assert!(patterns.first_match(b"a.c").is_some());
    assert!(
        patterns.first_match(b"abc").is_none(),
        "the dot must match itself when the caller asked for literal text"
    );
}

#[test]
fn a_regular_expression_is_one_when_asked() {
    let patterns = Patterns::compile(&["a.c".to_owned()], true, true)
        .unwrap_or_else(|_| unreachable!("a valid expression compiles"));

    assert!(patterns.first_match(b"abc").is_some());
}

#[test]
fn matching_ignores_case_unless_asked() {
    let insensitive = Patterns::compile(&["DONE".to_owned()], false, false)
        .unwrap_or_else(|_| unreachable!("a literal always compiles"));
    let sensitive = Patterns::compile(&["DONE".to_owned()], false, true)
        .unwrap_or_else(|_| unreachable!("a literal always compiles"));

    assert!(insensitive.first_match(b"done").is_some());
    assert!(sensitive.first_match(b"done").is_none());
}

#[test]
fn the_first_pattern_given_is_the_one_reported() {
    let patterns = Patterns::compile(&["one".to_owned(), "two".to_owned()], false, true)
        .unwrap_or_else(|_| unreachable!("literals always compile"));

    assert_eq!(patterns.first_match(b"two one"), Some((0, "one")));
}

#[test]
fn a_bad_expression_names_itself() {
    let error = Patterns::compile(&["a(".to_owned()], true, true);
    let (source, _reason) = error
        .err()
        .unwrap_or_else(|| unreachable!("`a(` is invalid"));

    assert_eq!(source, "a(");
}

#[test]
fn an_invalid_literal_is_still_a_literal() {
    // `a(` is not a valid expression, but as text it is ordinary.
    let patterns = Patterns::compile(&["a(".to_owned()], false, true)
        .unwrap_or_else(|_| unreachable!("escaping makes any text valid"));

    assert!(patterns.first_match(b"a(").is_some());
}

#[test]
fn pattern_size_is_bounded() {
    let error = Patterns::compile(&["x".repeat(4097)], false, true)
        .err()
        .unwrap_or_else(|| unreachable!("an oversized literal is rejected"));

    assert!(error.1.contains("4096"), "{}", error.1);
}

#[test]
fn pattern_count_is_bounded() {
    let patterns = vec!["x".to_owned(); 33];
    let error = Patterns::compile(&patterns, false, true)
        .err()
        .unwrap_or_else(|| unreachable!("too many patterns are rejected"));

    assert!(error.1.contains("32"), "{}", error.1);
}

#[test]
fn aggregate_pattern_size_is_bounded() {
    let patterns = vec!["x".repeat(4096); 5];
    let error = Patterns::compile(&patterns, false, true)
        .err()
        .unwrap_or_else(|| unreachable!("oversized aggregate patterns are rejected"));

    assert!(error.1.contains("16384"), "{}", error.1);
}

/// Feed a scanner one run's stream, split at the given byte offsets.
fn scan(stream: &[u8], splits: &[usize]) -> Option<RunView> {
    let mut scanner = scanner();
    let mut at = 0;
    let mut finished = None;
    for &next in splits.iter().chain(std::iter::once(&stream.len())) {
        let chunk = &stream[at..next];
        at = next;
        finished = finished.or_else(|| scanner.push(chunk));
    }
    finished
}

const MARKER: &[u8] = b"__LIBTMUX_MCP_DONE_0123456789abcdef0123456789abcdef__";

fn scanner() -> Scanner {
    let mut opened = MARKER.to_vec();
    opened.extend_from_slice(b":BEGIN");
    let mut closed = MARKER.to_vec();
    closed.push(b':');
    Scanner::new(opened, closed)
}

fn one_run() -> Vec<u8> {
    let mut stream = Vec::new();
    stream.extend_from_slice(
        br"display-message -p '__LIBTMUX_MCP_DONE_''0123456789abcdef0123456789abcdef''__:BEGIN'",
    );
    stream.extend_from_slice(b"\r\n\r\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":BEGIN\r\nhi\r\n\r\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":42\r\n");
    stream
}

#[test]
fn exact_physical_completion_lines_report_status() {
    let view = scan(&one_run(), &[]).unwrap_or_else(|| unreachable!("the run completed"));

    assert_eq!(view.exit_status, Some(42));
    assert_eq!(view.output, "hi\n");
    assert_eq!(view.bytes, b"hi\r\n".len());
    assert!(!view.truncated);
}

#[test]
fn command_output_counts_ignore_echo_markers_and_prompt() {
    let mut scanner = Scanner::new(b"open".to_vec(), b"close".to_vec());
    assert!(scanner.push(&vec![b'x'; OUTPUT_LIMIT + 1]).is_none());
    let body = b"\x1b[31mred\x1b[0m";
    assert!(scanner.push(b"\r\nopen\r\n").is_none());
    assert!(scanner.push(body).is_none());
    let progress = scanner.progress();
    let waiting = progress.output.view(
        scanner.retained(),
        "%0".to_owned(),
        RunOutcome::Deadline,
        None,
    );
    assert_eq!(waiting.bytes, body.len());
    assert!(!waiting.truncated);
    let closed = scanner.unfinished(RunOutcome::PaneClosed, "%0".to_owned());
    assert_eq!(closed.bytes, body.len());
    assert!(!closed.truncated);
    let view = scanner
        .push(b"\r\nclose0\r\nprompt $ ")
        .unwrap_or_else(|| unreachable!("the status record completes the run"));
    assert_eq!(view.output, "red");
    assert_eq!(view.bytes, body.len());
    assert!(!view.truncated);
}

#[test]
fn scanner_publishes_state_at_a_trimmed_body_start() {
    let mut scanner = scanner();
    let mut body = b"\x1b[31mred".to_vec();
    body.resize(OUTPUT_LIMIT + 4, b'x');
    let mut stream = MARKER.to_vec();
    stream.extend_from_slice(b":BEGIN\n");
    stream.extend_from_slice(&body);

    assert!(scanner.push(&stream).is_none());
    let progress = scanner.progress();
    let view = progress.output.view(
        scanner.retained(),
        "%0".to_owned(),
        RunOutcome::Cancelled,
        None,
    );
    assert_eq!(view.bytes - scanner.retained().len(), 4);
    assert!(view.truncated);
    let text = view.output;
    assert!(text.starts_with("red"));
    assert_eq!(text.len(), OUTPUT_LIMIT - 1);

    let closed = scanner.unfinished(RunOutcome::PaneClosed, "%0".to_owned());
    assert!(closed.output.starts_with("red"));
    assert_eq!(closed.bytes, body.len());
    assert!(closed.truncated);
}

#[test]
fn scanner_publishes_each_retained_byte_once() {
    const CHUNK: usize = 1024;
    let mut scanner = Scanner::new(b"open".to_vec(), b"close".to_vec());
    let chunk = [b'x'; CHUNK];
    let chunks = OUTPUT_LIMIT / CHUNK + 64;
    let mut published = 0;
    let mut mirror = RetainedBytes::new();

    for _ in 0..chunks {
        assert!(scanner.push(&chunk).is_none());
        let progress = scanner.progress();
        published += progress.publication_bytes();
        mirror.discard(progress.discarded);
        mirror.append(progress.appended);
        assert_eq!(mirror.as_slice(), scanner.retained());
    }

    assert_eq!(published, chunks * CHUNK);
}

#[test]
fn scanner_compacts_dropped_storage_in_batches() {
    const CHUNK: usize = 1024;
    let mut scanner = Scanner::new(b"open".to_vec(), b"close".to_vec());
    let chunk = [b'x'; CHUNK];

    for _ in 0..OUTPUT_LIMIT / CHUNK + 32 {
        assert!(scanner.push(&chunk).is_none());
    }
    assert_eq!(scanner.retained().len(), OUTPUT_LIMIT);
    assert!(scanner.physical_bytes() > OUTPUT_LIMIT);

    let mut previous = scanner.physical_bytes();
    let mut compacted = false;
    for _ in 0..COMPACT_AFTER / CHUNK {
        assert!(scanner.push(&chunk).is_none());
        let current = scanner.physical_bytes();
        compacted |= current < previous;
        previous = current;
    }
    assert_eq!(scanner.retained().len(), OUTPUT_LIMIT);
    assert!(compacted);
    assert!(scanner.physical_bytes() <= OUTPUT_LIMIT + COMPACT_AFTER);
}

#[test]
fn scanner_releases_an_oversized_chunk_allocation() {
    let mut scanner = Scanner::new(b"open".to_vec(), b"close".to_vec());
    let chunk = vec![b'x'; OUTPUT_LIMIT * 4];

    assert!(scanner.push(&chunk).is_none());

    assert_eq!(scanner.retained().len(), OUTPUT_LIMIT);
    assert!(scanner.physical_capacity() <= OUTPUT_LIMIT + COMPACT_AFTER);
    assert!(scanner.frame_line_capacity() <= 128);
}

#[test]
fn dropping_the_command_echo_does_not_truncate_a_silent_result() {
    let mut scanner = Scanner::new(b"open".to_vec(), b"close".to_vec());
    let mut echo = vec![b'x'; OUTPUT_LIMIT + 1];
    echo.extend_from_slice(b"\nopen\n\nclose0\n$ ");
    let silent = scanner
        .push(&echo)
        .unwrap_or_else(|| unreachable!("the shell reported status zero"));
    assert!(silent.output.is_empty());
    assert!(!silent.truncated);
    assert_eq!(silent.bytes, 0);
}

#[test]
fn an_incomplete_closing_line_does_not_suspend_trimming() {
    let mut scanner = scanner();
    let mut chunk = MARKER.to_vec();
    chunk.extend_from_slice(b":BEGIN\n");
    chunk.resize(OUTPUT_LIMIT + 32, b'x');
    chunk.extend_from_slice(MARKER);
    chunk.extend_from_slice(b":12");

    assert!(scanner.push(&chunk).is_none());

    assert_eq!(scanner.retained().len(), OUTPUT_LIMIT);
}

#[test]
fn completed_output_resumes_at_the_trim_checkpoint() {
    let ending = [b"\n".as_slice(), MARKER, b":0\n".as_slice()].concat();
    let mut body = b"\x1b[31mred".to_vec();
    body.resize(OUTPUT_LIMIT + 4 - ending.len(), b'x');
    let mut stream = MARKER.to_vec();
    stream.extend_from_slice(b":BEGIN\n");
    stream.extend_from_slice(&body);
    stream.extend_from_slice(&ending);
    let mut scanner = scanner();

    let view = scanner
        .push(&stream)
        .unwrap_or_else(|| unreachable!("the completed run is whole"));

    assert_eq!(view.bytes, body.len());
    assert!(view.truncated);
    assert!(
        view.output.starts_with("red"),
        "output prefix was {:?}",
        view.output.get(..4),
    );
}

#[test]
fn a_run_split_between_its_marker_and_its_status_is_still_read() {
    // tmux decides where a chunk ends. Splitting immediately after the
    // closing prefix leaves the status digits for a later chunk.
    let stream = one_run();
    let after_marker = stream.len() - "42\r\n".len();

    let view = scan(&stream, &[after_marker])
        .unwrap_or_else(|| unreachable!("a split chunk must not lose the run"));

    assert_eq!(view.exit_status, Some(42));
    assert_eq!(view.output, "hi\n");
}

#[test]
fn a_run_split_at_every_byte_is_still_read() {
    let stream = one_run();
    let splits: Vec<usize> = (1..stream.len()).collect();

    let view = scan(&stream, &splits)
        .unwrap_or_else(|| unreachable!("no chunk boundary may lose the run"));

    assert_eq!(view.exit_status, Some(42));
    assert_eq!(view.output, "hi\n");
}

#[test]
fn opening_record_separators_are_not_command_output() {
    for separator in [b"\n".as_slice(), b"\r\n"] {
        let mut stream = b"echo source\r\n".to_vec();
        stream.extend_from_slice(MARKER);
        stream.extend_from_slice(b":BEGIN");
        stream.extend_from_slice(separator);
        stream.extend_from_slice(b"BODY\r\n\r\n");
        stream.extend_from_slice(MARKER);
        stream.extend_from_slice(b":0\r\n");
        let splits: Vec<usize> = (1..stream.len()).collect();

        let view = scan(&stream, &splits)
            .unwrap_or_else(|| unreachable!("every separator split must complete"));

        assert_eq!(view.exit_status, Some(0));
        assert_eq!(view.output, "BODY\n");
    }
}

#[test]
fn a_run_that_never_answered_is_reported_as_no_shell() {
    let mut scanner = scanner();
    assert!(scanner.push(b"some editor drew a screen").is_none());

    let view = scanner.unfinished(RunOutcome::Deadline, "%0".to_owned());

    assert_eq!(view.outcome, RunOutcome::NoShell);
    assert!(view.exit_status.is_none());
}

#[test]
fn a_run_still_going_at_its_deadline_keeps_that_outcome() {
    let mut scanner = scanner();
    let stream = [MARKER, b":BEGIN\nworking".as_slice()].concat();
    assert!(scanner.push(&stream).is_none());

    let view = scanner.unfinished(RunOutcome::Deadline, "%0".to_owned());

    assert_eq!(
        view.outcome,
        RunOutcome::Deadline,
        "the shell answered, so the command is merely slow"
    );
}

#[test]
fn a_half_arrived_status_is_not_reported() {
    let mut scanner = scanner();
    let stream = [
        MARKER,
        b":BEGIN\nout\n".as_slice(),
        MARKER,
        b":12".as_slice(),
    ]
    .concat();

    assert!(
        scanner.push(&stream).is_none(),
        "reading 1 from a status of 12 would be worse than waiting"
    );
}

#[test]
fn marker_lookalikes_are_command_output() {
    let mut scanner = scanner();
    let mut stream = Vec::new();
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":BEGIN\n");
    stream.push(b'x');
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":0\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":BEGIN suffix\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":256\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":not-a-status\n\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":00\nafter-lookalike\n");
    stream.extend_from_slice(MARKER);
    stream.extend_from_slice(b":0\n");

    let view = scanner
        .push(&stream)
        .unwrap_or_else(|| unreachable!("the exact closing line completes"));

    assert!(view.output.starts_with("x__LIBTMUX_MCP_DONE_"));
    assert!(view.output.contains(":BEGIN suffix\n"));
    assert!(view.output.contains(":256\n"));
    assert!(view.output.contains(":00\n"));
    assert_eq!(view.exit_status, Some(0));
}

/// No frame line may exceed a terminal's canonical input limit.
///
/// The frame is typed into a pane, not piped, so every line passes through a
/// terminal in canonical mode. `MAX_CANON` bounds one such line: 1024 bytes
/// on macOS and the BSDs against 4096 on Linux. A longer line is never
/// delivered, so the shell waits at its continuation prompt and the run
/// reports `no_shell` until it times out -- with no error anywhere, because
/// nothing failed, the input simply never arrived.
///
/// Joined with `; `, the bash trap setup reached 1715 bytes and zsh 1115.
/// Both worked on Linux and neither could work on macOS.
///
/// The frame is staged in a tmux buffer now, so its own lines are read over
/// the socket rather than typed. The gate stays because it is cheap and it
/// keeps the frame deliverable if staging is ever bypassed.
#[test]
fn no_frame_line_exceeds_a_terminal_input_limit() {
    // macOS and the BSDs, which is the tightest limit this runs against.
    const MAX_CANON: usize = 1024;

    for shell in [b"sh".as_slice(), b"bash", b"zsh"] {
        for suppress_history in [false, true] {
            let payload = render_payload(
                OsStr::new("/opt/homebrew/bin/tmux"),
                Path::new("/tmp/libtmux-rs-test/agent-preserves-raw.sock"),
                "pid 123 started 456",
                "63bdf5760a1f845190b25ac835320917",
                shell,
                OsStr::new("printf body # trailing comment"),
                suppress_history,
            );
            let longest = payload
                .as_bytes()
                .split(|byte| *byte == b'\n')
                .map(<[u8]>::len)
                .max()
                .unwrap_or(0);

            assert!(
                longest < MAX_CANON,
                "{} frame has a {longest}-byte line, over the {MAX_CANON}-byte \
                 terminal limit; it cannot be typed into a pane on macOS",
                String::from_utf8_lossy(shell)
            );
        }
    }
}

/// The typed line must fit a terminal whatever the command weighs.
///
/// This is the line that actually reaches the pty, so it answers both limits
/// that drop pane input: `MAX_CANON` per line, and the pty input queue for a
/// burst the shell has not drained. It names the tmux binary, the socket and
/// the buffer, and never the command, so a caller cannot grow it. Before
/// staging, a 16 KiB command produced a 16 KiB line and was truncated on
/// Linux too, not only on macOS.
#[test]
fn the_typed_line_never_carries_the_command() {
    // macOS and the BSDs, which is the tightest limit this runs against.
    const MAX_CANON: usize = 1024;

    let executable = OsStr::new("/opt/homebrew/bin/tmux");
    let socket = Path::new("/tmp/libtmux-rs-test/agent-preserves-raw.sock");
    let huge = "printf ".to_owned() + &"z".repeat(16 * 1024);

    for command in [OsStr::new("printf body"), OsStr::new(&huge)] {
        for suppress_history in [false, true] {
            let frame = frame_with_random(
                executable,
                socket,
                "pid 123 started 456",
                b"bash",
                command,
                suppress_history,
                |bytes| {
                    bytes.fill(7);
                    Ok(())
                },
            )
            .expect("the frame renders");

            let staged = frame_path(&frame.nonce);
            let line = staged_line(&staged, b"bash", suppress_history);
            let bytes = line.as_bytes();

            assert!(
                bytes.len() < MAX_CANON,
                "the typed line is {} bytes, over the {MAX_CANON}-byte limit",
                bytes.len()
            );
            assert!(!bytes.contains(&b'\n'), "the typed line must stay one line");
            assert!(
                find(bytes, b"printf").is_none(),
                "the command must travel in the buffer, not the typed line"
            );
            assert!(
                find(bytes, staged.as_os_str().as_bytes()).is_some(),
                "the typed line must name the file holding the frame"
            );
        }
    }
}

/// A staged frame removes itself, and cannot be aimed at an existing file.
///
/// The typed line's trailing removal only runs if the frame returns, so a
/// command that calls `exit` used to strand its frame in `/tmp`; three were
/// left behind by one pass of this suite. Both readers consume the whole file
/// before `eval` runs, so the frame can unlink itself first and cover every
/// way a run can end.
#[tokio::test]
async fn a_staged_frame_removes_itself_and_refuses_an_occupied_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let path = std::env::temp_dir().join(format!(
        "libtmux-mcp-frame-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);

    stage_frame(path.clone(), OsString::from("( : )"))
        .await
        .expect("the frame is staged");

    let staged = std::fs::read(&path).expect("the frame is readable");
    let first = staged
        .split(|byte| *byte == b'\n')
        .next()
        .expect("the frame has a first line");
    assert!(
        find(first, b"/bin/rm").is_some() && find(first, path.as_os_str().as_bytes()).is_some(),
        "the frame must remove itself first, got {:?}",
        String::from_utf8_lossy(first)
    );
    assert!(
        find(first, b"|| :").is_some(),
        "a refused unlink must not trip `set -e` and strand the run"
    );

    let mode = std::fs::metadata(&path)
        .expect("the frame is stat-able")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the command must stay private to its owner");

    // `create_new` is what keeps a planted path from redirecting the write.
    stage_frame(path.clone(), OsString::from("( : )"))
        .await
        .expect_err("an occupied path is refused");

    std::fs::remove_file(&path).expect("the frame is removed");
}

/// A non-`Closed` shutdown error propagates rather than being tolerated.
///
/// `wait_for_text` tolerates only `ControlModeErrorKind::Closed` from
/// `output.shutdown()`; every other shutdown error is real and must discard
/// the view being built. Nothing in the ordinary tool path can reach that
/// branch, since [`crate::exec::wait_for_text`] always attaches with
/// [`libtmux::tokio::ControlLimits::default`], which no ordinary pane output
/// exceeds -- this is why `wait_for_text_with_limits` exists.
///
/// Attaches before sending the adversarial line, rather than sending it a
/// fixed delay after spawning a concurrent wait: attach-then-consume are
/// split at `wait_on_output` for exactly this, so this test can prove attach
/// is complete before the flood starts instead of racing it.
#[tokio::test]
async fn wait_for_text_surfaces_a_frame_budget_error_instead_of_tolerating_it() {
    use libtmux::tokio::ControlLimits;
    use libtmux::tokio::test::TestServer;

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let Some(guard) = crate::test_support::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let receipt = server
        .new_session("wait-frame-budget")
        .await
        .expect("session starts");
    let session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");
    let pane = session.panes().await.expect("panes list").remove(0);

    // Comfortably above the connection's own opening handshake and the
    // narrowing command's reply, and comfortably below the one long line the
    // pane is made to print once attached.
    let tiny = ControlLimits::default().max_line_bytes(256);
    let output = pane
        .stream_output_with_limits(tiny)
        .await
        .expect("attaching on a quiet pane succeeds");

    // Sent only now that attach and narrow have provably finished: the very
    // next line tmux reports on this connection already exceeds the budget.
    pane.send_line("printf '%s\\n' \"$(head -c 4096 /dev/zero | tr '\\0' A)\"")
        .await
        .expect("the adversarial line is sent");

    // A run of 10 `A`s: absent from the echoed command line above, which
    // types the letter only in isolation, so this never matches the echo.
    // It also never arrives as a delivered chunk: tmux's own protocol line
    // carrying it is what exceeds the budget, so the connection dies before
    // that line becomes an `Event::Output` this stream could read.
    let patterns =
        Patterns::compile(&["AAAAAAAAAA".to_owned()], false, false).expect("pattern compiles");
    let stops = Patterns::compile(&[], false, false).expect("empty stop patterns compile");
    let cancelled = CancellationToken::new();
    let echoes = PaneEchoes::new();

    let error = wait_on_output(
        &pane,
        output,
        &patterns,
        &stops,
        Duration::from_secs(5),
        &cancelled,
        EchoContext {
            echoes: &echoes,
            key: None,
        },
    )
    .await
    .expect_err("a too-small frame budget is a real shutdown error, not a tolerated Closed");
    assert!(
        matches!(error, Error::ControlModeFrameTooLarge { .. }),
        "the frame-budget error surfaces rather than being swallowed: {error:?}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// S2 (echo contract), attached-before-send variant: a wait that is already
/// watching before a command is even typed must still match the command's
/// real output, not the echo of the line it submitted.
///
/// Attaches before dispatching `send_keys`, rather than racing a concurrent
/// wait against it: `tokio::spawn`ing the wait first proves nothing on a
/// single-threaded test runtime, since the spawned task does not run a step
/// until the spawning task yields, so `send_keys`'s own first await point
/// could easily run before the wait's. `pane.stream_output` awaited to
/// completion is the same seam
/// `wait_for_text_surfaces_a_frame_budget_error_instead_of_tolerating_it`
/// above uses for exactly this: attach, then, only once that is provably
/// done, act.
///
/// Goes through the real `send_keys` tool method (not a raw `send-keys`
/// dispatch) so the echo this test defends against is recorded exactly as
/// production code records it.
#[tokio::test]
async fn a_wait_attached_before_the_send_matches_output_not_its_submitted_echo() {
    use rmcp::handler::server::wrapper::Parameters;

    use crate::{SendKeysArgs, TmuxTools};

    let guard = libtmux::tokio::test::TestServer::builder()
        .start()
        .await
        .expect("tmux starts");
    let Some(guard) = crate::test_support::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let receipt = server
        .new_session("echo-contract-s2-before")
        .await
        .expect("session starts");
    let session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");
    let pane = session.panes().await.expect("panes list").remove(0);

    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        server
            .cmd(
                libtmux::tokio::Command::new("display-message")
                    .arg("-p")
                    .arg("-t")
                    .arg(pane.id().to_string())
                    .arg("#{cursor_x},#{cursor_y}"),
            )
            .await
            .ok()
            .map(|result| result.stdout_lossy().trim().to_owned())
            .is_some_and(|reading| !reading.is_empty() && reading != "0,0")
    })
    .await
    .expect("the pane draws a prompt");

    let tools = TmuxTools::builder(server.clone()).caller(None).build();

    // Attached before anything is typed: proves this wait cannot be
    // answered by a screen it only read after the command already ran.
    let output = pane
        .stream_output()
        .await
        .expect("attaching on a quiet pane succeeds");

    tools
        .send_keys(Parameters(SendKeysArgs {
            pane: pane.id().to_string(),
            text: Some("sleep 1; echo MARKER".to_owned()),
            keys: None,
            enter: true,
        }))
        .await
        .expect("the command is sent");

    let patterns =
        Patterns::compile(&["MARKER".to_owned()], false, false).expect("pattern compiles");
    let stops = Patterns::compile(&[], false, false).expect("empty stop patterns compile");
    let cancelled = CancellationToken::new();
    let generation = server.generation().await.expect("server generation");
    let key = EchoKey::new(generation, server.socket_path(), pane.id().as_ref())
        .expect("a key builds against a live socket");

    let started = std::time::Instant::now();
    let view = wait_on_output(
        &pane,
        output,
        &patterns,
        &stops,
        Duration::from_secs(5),
        &cancelled,
        EchoContext {
            echoes: &tools.echoes,
            key: Some(&key),
        },
    )
    .await
    .expect("the wait completes");

    assert_eq!(
        view.outcome,
        WaitOutcome::Matched,
        "must not time out over the masked echo either: {view:?}"
    );
    // A match on the submitted line's own echo would land in a few
    // milliseconds; the real `echo MARKER` output cannot exist before the
    // pane's `sleep 1` returns.
    assert!(
        started.elapsed() >= Duration::from_millis(800),
        "matched after only {:?}, too fast to be sleep 1's real output",
        started.elapsed()
    );
    assert!(
        view.text.lines().any(|line| line.trim() == "MARKER"),
        "the bare output line must be in the reported text: {:?}",
        view.text
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

fn stalled_listing_client(directory: &Path, tmux: &Path) -> std::path::PathBuf {
    use libtmux::tokio::test::install_executable_bytes;

    let executable = directory.join("tmux-wait");
    let mut script = OsString::from("#!/bin/sh\ncd ");
    script.push(quote_shell_word(directory.as_os_str()));
    script.push(
        r#" || exit 1
for arg do
  case "$arg" in list-panes|*' ; list-panes '*) ;; *) continue ;; esac
  if [ -f detaching ]; then
    echo $$ > listing-started
    exec sleep 60
  fi
done
exec "#,
    );
    script.push(quote_shell_word(tmux.as_os_str()));
    script.push(" \"$@\"\n");
    install_executable_bytes(&executable, script.as_bytes()).expect("install test client");
    executable
}

#[tokio::test]
async fn a_stalled_pane_lookup_after_detach_obeys_the_wait_budget() {
    use libtmux::tokio::test::{TestServer, retry_until};

    let guard = TestServer::new().await.expect("tmux starts");
    let Some(guard) = crate::test_support::control_fixture(guard).await else {
        return;
    };
    let native = guard.server();
    let session = guard.session("wait-limits").await.expect("session starts");
    let id = session
        .panes()
        .await
        .expect("list panes")
        .remove(0)
        .id()
        .clone();
    let directory = guard.socket_path().parent().expect("socket directory");
    let tmux = native.resolved_tmux_executable().expect("tmux executable");
    let executable = stalled_listing_client(directory, &tmux);
    let stalled = directory.join("listing-started");
    let armed = directory.join("detaching");
    let server = libtmux::tokio::Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("client");
    let pane = server
        .pane_by_id(&id)
        .await
        .expect("pane lookup")
        .expect("live pane");
    let patterns = Patterns::compile(&["never-printed".into()], false, false).expect("pattern");
    let stops = Patterns::compile(&[], false, false).expect("stop patterns");
    let echoes = PaneEchoes::new();
    for expected in [WaitOutcome::Deadline, WaitOutcome::Cancelled] {
        let output = pane.stream_output().await.expect("observer attached");
        let token = CancellationToken::new();
        let detach = async {
            let clients = native.clients().await.expect("attached clients");
            assert_eq!(clients.len(), 1);
            std::fs::write(&armed, []).expect("arm lookup stall");
            clients
                .into_iter()
                .next()
                .expect("observer")
                .detach()
                .await
                .expect("detach observer");
            retry_until(Duration::from_secs(2), async || stalled.exists())
                .await
                .expect("post-detach lookup reached tmux");
            if expected == WaitOutcome::Cancelled {
                token.cancel();
            }
        };
        let wait = wait_on_output(
            &pane,
            output,
            &patterns,
            &stops,
            if expected == WaitOutcome::Cancelled {
                Duration::from_secs(30)
            } else {
                Duration::from_secs(1)
            },
            &token,
            EchoContext {
                echoes: &echoes,
                key: None,
            },
        );
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(wait, detach) })
                .await
                .expect("wait must interrupt a stalled pane lookup");
        let view = result.expect("clean observer termination");
        assert_eq!(view.outcome, expected);
        assert_eq!(view.matched_index, None);
        assert_eq!(view.matched_pattern, None);
        std::fs::remove_file(&armed).expect("disarm");
        std::fs::remove_file(&stalled).expect("remove marker");
    }
    server.shutdown().await.expect("reap abandoned lookup");
    std::fs::remove_file(executable).expect("remove test client");
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn a_wait_without_patterns_reports_the_first_fresh_text() {
    let guard = libtmux::tokio::test::TestServer::new()
        .await
        .expect("tmux starts");
    let Some(guard) = crate::test_support::control_fixture(guard).await else {
        return;
    };
    let session = guard.session("any-output").await.expect("session starts");
    let pane = session.panes().await.expect("list panes").remove(0);
    let output = pane.stream_output().await.expect("observer attached");
    pane.send_line("printf any-output-witness")
        .await
        .expect("send line");
    let patterns = Patterns::compile(&[], false, false).expect("empty patterns");
    let echo = PaneEchoes::new();
    let view = wait_on_output(
        &pane,
        output,
        &patterns,
        &patterns,
        Duration::from_secs(4),
        &CancellationToken::new(),
        EchoContext {
            echoes: &echo,
            key: None,
        },
    )
    .await
    .expect("wait completes");
    assert_eq!(view.outcome, WaitOutcome::Matched);
    assert!(view.bytes > 0);
    assert!(!view.text.is_empty());
    assert_eq!(view.matched_pattern, None);
    guard.shutdown().await.expect("fixture closes");
}
