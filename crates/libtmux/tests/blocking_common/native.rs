use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use libtmux_core::{CommandKind, Error, NewSession, PaneKey};

use crate::blocking::{
    CancellationToken, DispatchLimits, OutputLimits, RequestOptions, RequestTimeout, Server,
};

pub(super) struct Fixture {
    root: tempfile::TempDir,
    executable: OsString,
    pub(super) server: Server,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let fixture = Self::empty();
        fixture.start();
        fixture.checked(["set-option", "-g", "status", "off"]);
        fixture
    }

    fn empty() -> Self {
        let root = crate::fixture::directory().unwrap();
        let executable = std::env::var_os("LIBTMUX_TEST_TMUX")
            .filter(|value| !value.to_string_lossy().trim().is_empty())
            .unwrap_or_else(|| "tmux".into());
        let server = Server::at(root.path().join("s"))
            .unwrap()
            .with_executable(executable.clone());
        Self {
            root,
            executable,
            server,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(["-N", "-S"])
            .arg(self.root.path().join("s"))
            .args(["-f", "/dev/null"])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("LIBTMUX_SOCKET")
            .env_remove("LIBTMUX_SOCKET_PATH")
            .env_remove("LIBTMUX_SOCKET_NAME")
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::null());
        command
    }

    pub(super) fn checked(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "fixture command failed: {output:?}"
        );
        output
    }

    #[track_caller]
    fn stop(&self) {
        self.checked(["kill-server"]);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = self.command().arg("list-sessions").output().unwrap();
            if Error::absent_socket(
                self.server.socket_path(),
                result.status.code(),
                &result.stdout,
                &result.stderr,
                false,
            )
            .is_some()
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "fixture socket still accepts clients"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[track_caller]
    fn start(&self) {
        let output = Command::new(&self.executable)
            .arg("-S")
            .arg(self.root.path().join("s"))
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "fixture",
                "sleep 30",
            ])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("LIBTMUX_SOCKET")
            .env_remove("LIBTMUX_SOCKET_PATH")
            .env_remove("LIBTMUX_SOCKET_NAME")
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "fixture starts: {output:?}");
    }

    fn screen(&self) -> PaneKey {
        let created = self
            .server
            .new_session(
                NewSession::new("screen")
                    .size(12, 4)
                    .command("printf 'abcdefghijklmno\\n'; exec sleep 30"),
            )
            .unwrap();
        let key = created.pane().clone();
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let bytes = self.server.capture(&key).unwrap();
            if bytes == b"abcdefghijkl\nmno\n\n\n" {
                break;
            }
            assert!(
                Instant::now() < end,
                "screen did not become ready: {bytes:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        key
    }

    fn isolated_client(&self, reported_version: Option<&str>) -> OsString {
        use std::os::unix::ffi::OsStrExt as _;

        let executable = self.root.path().join("ordinary-client");
        std::fs::write(
            self.root.path().join("tmux-path"),
            self.executable.as_bytes(),
        )
        .unwrap();
        if let Some(version) = reported_version {
            std::fs::write(self.root.path().join("version"), version).unwrap();
        }
        std::fs::write(&executable, b"#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\nroot=Path(__file__).parent\nif (root/'count').exists():\n with (root/'count').open('ab') as count: count.write(b'x')\nif '-V' in sys.argv[1:] and (root/'version').exists():\n print('tmux '+(root/'version').read_text()); sys.exit(0)\nprogram=os.fsdecode((root/'tmux-path').read_bytes())\nos.execvp(program,[program,'-f','/dev/null',*sys.argv[1:]])\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        executable.into_os_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").output();
    }
}

#[test]
fn native_fixture_socket_parent_is_private() {
    let fixture = Fixture::empty();
    assert_eq!(
        std::fs::metadata(fixture.root.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o700
    );
}

#[test]
fn ordinary_key_capture_uses_two_clients() {
    let fixture = Fixture::new();
    let key = fixture.screen();
    let server = fixture
        .server
        .clone()
        .with_executable(fixture.isolated_client(None));
    let count = fixture.root.path().join("count");
    std::fs::write(&count, b"").unwrap();
    assert_eq!(server.capture(&key).unwrap(), b"abcdefghijkl\nmno\n\n\n");
    assert_eq!(std::fs::read(&count).unwrap().len(), 2);
}

#[test]
fn an_absent_endpoint_is_classified_for_every_shared_read() {
    let fixture = Fixture::empty();
    let server = fixture
        .server
        .clone()
        .with_executable(fixture.isolated_client(Some("3.3")));
    for error in [
        server.generation().unwrap_err(),
        server
            .snapshots::<libtmux_core::SessionSnapshot>()
            .unwrap_err(),
        server.observe_pane("%0".parse().unwrap()).unwrap_err(),
    ] {
        assert!(
            matches!(error.operation_error(), Some(Error::ServerGone)),
            "{error:?}"
        );
        assert_eq!(
            error.operation_effect(),
            Some(libtmux_core::Effect::Observation)
        );
    }
    fixture.start();
    let key = server.observe_pane("%0".parse().unwrap()).unwrap();
    fixture.checked(["kill-server"]);
    for error in [
        server
            .snapshots::<libtmux_core::SessionSnapshot>()
            .unwrap_err(),
        server.capture(&key).unwrap_err(),
    ] {
        assert!(
            matches!(error.operation_error(), Some(Error::ServerGone)),
            "{error:?}"
        );
        assert_eq!(
            error.operation_effect(),
            Some(libtmux_core::Effect::Observation)
        );
    }
}

#[test]
fn a_duplicate_name_is_refused_without_a_replay_guarantee() {
    let fixture = Fixture::new();
    let error = fixture
        .server
        .new_session(NewSession::new("fixture"))
        .unwrap_err();
    assert!(matches!(
        error.operation_error(),
        Some(Error::SessionNameInUse)
    ));
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Unknown)
    );
    fixture.checked([
        "set-hook",
        "-g",
        "after-new-session",
        "new-session -d -s created",
    ]);
    let error = fixture
        .server
        .new_session(NewSession::new("created").command("sleep 30"))
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    let receipt = error.creation_receipt().unwrap();
    assert!(
        fixture
            .checked(["list-sessions", "-F", "#{session_id}"])
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|row| row == receipt.session().to_string().as_bytes())
    );
}

#[test]
fn real_tmux_creation_observation_and_capture_share_object_identity() {
    let fixture = Fixture::new();
    let key = fixture.screen();
    let observed = fixture.server.observe_pane(key.id()).unwrap();
    assert_eq!(observed, key);
    assert_eq!(
        fixture.server.capture(&observed).unwrap(),
        b"abcdefghijkl\nmno\n\n\n"
    );
    fixture.checked([
        OsString::from("copy-mode"),
        OsString::from("-t"),
        key.id().to_string().into(),
    ]);
    assert_eq!(
        fixture.server.capture(&observed).unwrap(),
        b"abcdefghijkl\nmno\n\n\n"
    );
}

#[test]
fn capture_options_inherit_the_server_stdout_limit() {
    let fixture = Fixture::new();
    let created = fixture
        .server
        .new_session(NewSession::new("wide").size(1200, 1001).command(
            "awk 'BEGIN { line = sprintf(\"%01200d\", 0); for (i = 0; i < 1000; i++) print line; printf \"ready\" }'; exec sleep 30",
        ))
        .unwrap();
    let pane = created.pane();
    let deadline = Instant::now() + Duration::from_secs(5);
    let expected = loop {
        let captured = fixture.server.capture(pane).unwrap();
        if captured.ends_with(b"ready\n") {
            break captured;
        }
        assert!(
            Instant::now() < deadline,
            "wide pane did not finish writing"
        );
    };
    assert!(
        expected.len() > 1024 * 1024,
        "captured {} bytes",
        expected.len()
    );
    let options = RequestOptions::default().cancellation(CancellationToken::default());
    assert_eq!(
        fixture.server.capture_with(pane, options.clone()).unwrap(),
        expected
    );
    let overflow = fixture
        .server
        .capture_with(pane, options.max_stdout_bytes(1024 * 1024))
        .unwrap_err();
    assert!(matches!(
        overflow.operation_error(),
        Some(Error::ObservationFailed { source, .. }) if matches!(
            **source,
            Error::OutputLimit { stream: "stdout", limit: 1_048_576 }
        )
    ));
}

#[test]
fn generation_options_inherit_stderr_and_an_unbounded_server_timeout() {
    let fixture = Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .default_timeout(Duration::MAX)
        .output_limits(OutputLimits::default().max_stderr_bytes(8))
        .build()
        .unwrap();
    let options = RequestOptions::default().cancellation(CancellationToken::default());
    assert_eq!(
        server.request_options(options.clone()).unwrap().deadline(),
        None
    );
    let ordinary = server.generation().unwrap_err();
    let limited = server.generation_with(options.clone()).unwrap_err();
    let bounded = server
        .generation_with(options.clone().max_stdout_bytes(128))
        .unwrap_err();
    for error in [
        ordinary.operation_error().unwrap(),
        limited.operation_error().unwrap(),
        bounded.operation_error().unwrap(),
    ] {
        assert!(
            matches!(
                error,
                Error::ObservationFailed { source, .. } if matches!(
                    source.as_ref(),
                    Error::OutputLimit { stream: "stderr", limit: 8 }
                )
            ),
            "{error:?}"
        );
    }
    assert_eq!(
        server
            .generation_with(options.clone().max_stderr_bytes(1024))
            .unwrap(),
        fixture.server.generation().unwrap(),
    );
    let unbounded = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .default_timeout(Duration::MAX)
        .build()
        .unwrap();
    assert_eq!(
        unbounded.generation_with(options).unwrap(),
        unbounded.generation().unwrap()
    );
}

#[test]
fn absolute_deadline_and_pre_cancelled_creation_leave_no_session() {
    let fixture = Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .dispatch_limits(
            DispatchLimits::default()
                .max_in_flight(1)
                .acquire_timeout(Some(Duration::from_secs(1))),
        )
        .build()
        .unwrap();
    fixture.checked([
        "set-hook",
        "-g",
        "after-new-session",
        "wait-for blocking-request-deadline",
    ]);
    let holder = server.clone();
    let holding = std::thread::spawn(move || {
        holder.new_session(NewSession::new("holding").command("exec sleep 30"))
    });
    let ready = Instant::now() + Duration::from_secs(5);
    while !fixture
        .command()
        .args(["has-session", "-t", "=holding"])
        .output()
        .unwrap()
        .status
        .success()
    {
        assert!(Instant::now() < ready, "holder did not reach its hook");
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    let expired = server.new_session_with(
        NewSession::new("expired"),
        RequestOptions::default().timeout(RequestTimeout::At(deadline)),
    );
    let finished = Instant::now();
    let busy = server.new_session_with(
        NewSession::new("busy"),
        RequestOptions::default().cancellation(CancellationToken::default()),
    );
    fixture.checked(["wait-for", "-S", "blocking-request-deadline"]);
    holding.join().unwrap().unwrap();
    let cancellation = CancellationToken::default();
    cancellation.cancel();
    let lookup = server.find_or_create_session_with(
        NewSession::new("cancelled-lookup"),
        RequestOptions::default().cancellation(cancellation.clone()),
    );
    assert!(matches!(
        lookup.unwrap_err().operation_error(),
        Some(Error::CancelledBeforeSpawn)
    ));
    let cancelled = server.new_session_with(
        NewSession::new("cancelled"),
        RequestOptions::default().cancellation(cancellation),
    );

    assert!(finished >= deadline);
    let expired = expired.unwrap_err();
    assert!(
        matches!(expired.operation_error(), Some(Error::BeforeSpawn)),
        "{expired:?}"
    );
    assert_eq!(
        expired.operation_effect(),
        Some(libtmux_core::Effect::NotSubmitted)
    );
    let busy = busy.unwrap_err();
    assert!(
        matches!(busy.operation_error(), Some(Error::Busy { limit: 1 })),
        "{busy:?}"
    );
    assert_eq!(
        busy.operation_effect(),
        Some(libtmux_core::Effect::NotSubmitted)
    );
    let cancelled = cancelled.unwrap_err();
    assert!(
        matches!(
            cancelled.operation_error(),
            Some(Error::CancelledBeforeSpawn)
        ),
        "{cancelled:?}"
    );
    assert_eq!(
        cancelled.operation_effect(),
        Some(libtmux_core::Effect::NotSubmitted)
    );
    assert_eq!(
        fixture
            .checked(["list-sessions", "-F", "#{session_name}"])
            .stdout,
        b"fixture\nholding\n"
    );
}

#[test]
fn observing_a_generation_leaves_the_display_hook_untouched() {
    let fixture = Fixture::new();
    let expected = fixture.screen().generation();
    fixture.checked([
        "set-hook",
        "-g",
        "after-display-message",
        "set-environment -g HOOK_FIRED yes",
    ]);
    assert_eq!(fixture.server.generation().unwrap(), expected);
    let variable = || {
        fixture
            .command()
            .args(["show-environment", "-g", "HOOK_FIRED"])
            .output()
            .unwrap()
    };
    assert!(!variable().status.success());
    fixture.checked(["display-message", "-p", "#{pid}"]);
    assert_eq!(variable().stdout, b"HOOK_FIRED=yes\n");
}

#[test]
fn successful_capture_hook_output_cannot_become_screen_bytes() {
    let fixture = Fixture::new();
    let key = fixture.screen();
    fixture.checked([
        "set-hook",
        "-g",
        "after-capture-pane",
        "display-message -p 'private-hook-output'",
    ]);
    assert_eq!(
        fixture.server.capture(&key).unwrap(),
        b"abcdefghijkl\nmno\n\n\n"
    );
}

#[test]
fn failed_capture_hook_returns_an_observation_error_without_screen_bytes() {
    let fixture = Fixture::new();
    let key = fixture.screen();
    fixture.checked([
        "set-hook",
        "-g",
        "after-capture-pane",
        "display-message -p 'private-hook-output' ; if-shell -F 1 '}'",
    ]);
    let error = fixture.server.capture(&key).unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Observation)
    );
    assert!(matches!(
        error.operation_error().unwrap(),
        Error::Command {
            operation: CommandKind::CapturePane,
            ..
        }
    ));
    assert!(!format!("{error:?} {error}").contains("private-hook-output"));
}

#[test]
fn a_resized_viewport_fails_the_same_queue_extent_guard() {
    let fixture = Fixture::new();
    let key = fixture.screen();
    let observed = fixture
        .server
        .core
        .probe_pane(
            key.id(),
            fixture
                .server
                .request_options(RequestOptions::default())
                .unwrap(),
        )
        .unwrap();
    fixture.checked(["resize-window", "-t", "screen:", "-y", "7"]);
    let (output, late) = fixture
        .server
        .core
        .output(
            observed
                .capture_arguments(fixture.server.socket_path(), &key)
                .unwrap(),
            fixture
                .server
                .request_options(RequestOptions::default())
                .unwrap(),
            None,
        )
        .unwrap();
    let error = observed
        .decode_capture(output.status.code(), output.stdout, &output.stderr, late)
        .unwrap_err();
    assert!(matches!(
        error,
        Error::Command {
            operation: CommandKind::CapturePane,
            status: Some(1),
            ..
        }
    ));
    assert_eq!(error.effect(), libtmux_core::Effect::Observation);
    assert_eq!(fixture.server.observe_pane(key.id()).unwrap(), key);
}

#[test]
#[cfg(target_os = "linux")]
fn a_replacement_daemon_cannot_reuse_an_observed_pane_key() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::process::{Pid, PidfdFlags, pidfd_open};

    let fixture = Fixture::new();
    let key = fixture.server.observe_pane("%0".parse().unwrap()).unwrap();
    let pid = Pid::from_raw(i32::try_from(key.generation().pid()).unwrap()).unwrap();
    let daemon = pidfd_open(pid, PidfdFlags::empty()).unwrap();
    fixture.checked(["kill-server"]);
    let mut fds = [PollFd::new(&daemon, PollFlags::IN)];
    let timeout = Timespec::try_from(Duration::from_secs(3)).unwrap();
    assert!(
        poll(&mut fds, Some(&timeout)).unwrap() > 0,
        "old daemon has exited"
    );
    fixture.start();
    let replacement = fixture.server.observe_pane("%0".parse().unwrap()).unwrap();
    assert_ne!(key.generation(), replacement.generation());
    assert!(matches!(
        fixture.server.capture(&key),
        Err(ref error) if matches!(error.operation_error(), Some(Error::StalePane))
    ));
}

#[test]
fn a_cold_endpoint_uses_only_a_supported_executable_and_a_version_fence() {
    let fixture = Fixture::empty();
    let server = fixture
        .server
        .clone()
        .with_executable(fixture.isolated_client(None));
    let created = server
        .new_session(NewSession::new("cold").command("exec sleep 30"))
        .unwrap();
    assert_eq!(created.session().to_string(), "$0");
    assert_eq!(
        server.observe_pane(created.pane().id()).unwrap(),
        *created.pane()
    );
}

#[test]
fn find_or_create_starts_a_cold_daemon_and_refuses_its_replacement() {
    let fixture = Fixture::empty();
    let server = fixture
        .server
        .clone()
        .with_executable(fixture.isolated_client(None));
    let first = server
        .find_or_create_session(NewSession::new("fixture").command("exec cat"))
        .unwrap();
    assert!(matches!(first, crate::SessionOutcome::Created(_)));
    let old = server.bound_to(first.session_key().generation()).unwrap();
    fixture.stop();
    assert!(old.find_or_create_session("fixture").is_err());
    fixture.start();
    assert!(old.find_or_create_session("fixture").is_err());
    assert!(old.find_or_create_session("unexpected").is_err());
    assert_eq!(
        fixture
            .checked(["list-sessions", "-F", "#{session_name}"])
            .stdout,
        b"fixture\n",
    );
}

#[test]
fn a_pre_floor_executable_report_is_refused_before_creation() {
    let fixture = Fixture::empty();
    let server = fixture
        .server
        .clone()
        .with_executable(fixture.isolated_client(Some("3.3")));
    let error = server
        .new_session(NewSession::new("must-not-exist"))
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::NotSubmitted)
    );
    assert!(matches!(error.operation_error(), Some(Error::Version(_))));
    assert!(!fixture.root.path().join("s").exists());
}

#[test]
fn a_probe_error_is_not_permission_to_start_a_new_daemon() {
    let fixture = Fixture::empty();
    let component = fixture.root.path().join("ordinary-file");
    std::fs::write(&component, b"not a directory").unwrap();
    let server = Server::at(component.join("socket"))
        .unwrap()
        .with_executable(fixture.executable.clone());
    let error = server
        .new_session(NewSession::new("must-not-exist"))
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::NotSubmitted)
    );
    assert!(!matches!(
        error.operation_error(),
        Some(Error::UnconfirmedCreation { .. })
    ));
}

#[test]
fn a_stale_version_witness_cannot_create_on_the_replacement_version() {
    let fixture = Fixture::new();
    let actual = fixture.checked(["-V"]);
    let actual =
        libtmux_core::TmuxVersion::parse_executable_output(&fixture.executable, &actual.stdout)
            .unwrap();
    let floor = libtmux_core::TmuxVersion::parse_output(b"tmux 3.3a\n").unwrap();
    let expected = if actual == floor {
        libtmux_core::TmuxVersion::parse_output(b"tmux 3.8\n").unwrap()
    } else {
        floor
    };
    let error = fixture
        .server
        .create_qualified(
            NewSession::new("must-not-exist").command("exec sleep 30"),
            fixture
                .server
                .request_options(RequestOptions::default())
                .unwrap(),
            &expected,
            false,
        )
        .unwrap_err();
    assert_eq!(error.effect(), libtmux_core::Effect::Unknown);
    assert!(matches!(error, Error::UnconfirmedCreation { .. }));
    assert_eq!(
        fixture
            .checked(["list-sessions", "-F", "#{session_name}"])
            .stdout,
        b"fixture\n"
    );
}

#[test]
fn a_parked_creation_hook_preserves_the_real_ordinary_receipt() {
    let fixture = Fixture::new();
    fixture.checked([
        "set-hook",
        "-g",
        "after-new-session",
        "wait-for ordinary-receipt-gate",
    ]);
    let options = RequestOptions::default()
        .timeout(RequestTimeout::After(Duration::from_millis(500)))
        .max_stdout_bytes(65_536)
        .max_stderr_bytes(65_536);
    let result = fixture.server.new_session_with(
        NewSession::new("created-before-timeout").command("exec sleep 30"),
        options,
    );
    fixture.checked(["wait-for", "-S", "ordinary-receipt-gate"]);
    let error = result.unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    let Some(Error::CreationInterrupted { receipt, source }) = error.operation_error() else {
        panic!("{error}")
    };
    assert!(matches!(**source, Error::Deadline));
    assert_eq!(
        fixture.server.observe_pane(receipt.pane().id()).unwrap(),
        *receipt.pane()
    );
}

#[test]
fn cleanup_cannot_kill_a_replacement_session_with_the_same_id() {
    let fixture = Fixture::new();
    let original = fixture
        .server
        .new_session(NewSession::new("original"))
        .unwrap();
    fixture.stop();
    fixture.start();
    let replacement = fixture
        .server
        .new_session(NewSession::new("replacement"))
        .unwrap();
    assert_eq!(original.session(), replacement.session());
    assert_ne!(original.generation(), replacement.generation());
    assert!(fixture.server.kill_created_session(&original).is_err());
    assert_eq!(
        fixture
            .checked([
                "display-message",
                "-p",
                "-t",
                replacement.session().as_ref(),
                "#{session_name}"
            ])
            .stdout,
        b"replacement\n"
    );
    fixture.server.kill_created_session(&replacement).unwrap();
}

#[test]
fn snapshots_preserve_non_ascii_session_names_in_the_c_locale() {
    use libtmux_core::SessionSnapshot;

    if std::env::var_os("LC_ALL").as_deref() != Some(OsStr::new("C")) {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "blocking::native_contracts::snapshots_preserve_non_ascii_session_names_in_the_c_locale",
            ])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(output.status.success(), "C-locale snapshot: {output:?}");
        // A renamed test matches nothing and still exits 0.
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed"),
            "C-locale snapshot ran: {output:?}"
        );
        return;
    }

    let fixture = Fixture::new();
    fixture.checked(["rename-session", "-t", "fixture", "café"]);
    let snapshots = fixture.server.snapshots::<SessionSnapshot>().unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].session_name().as_bytes(), "café".as_bytes());
}

#[test]
fn snapshots_keep_the_observed_session_name_and_count_a_linked_window_once() {
    use libtmux_core::{ClientSnapshot, PaneSnapshot, SessionSnapshot, WindowSnapshot};

    let fixture = Fixture::new();
    let original = fixture
        .server
        .snapshots::<SessionSnapshot>()
        .unwrap()
        .remove(0);
    let peer = fixture.server.new_session(NewSession::new("peer")).unwrap();
    fixture.checked(["link-window", "-s", "fixture:0", "-t", "peer:7"]);
    fixture.checked(["rename-session", "-t", "fixture", "renamed"]);
    assert_eq!(original.session_name().as_bytes(), b"fixture");
    let current = fixture.server.snapshots::<SessionSnapshot>().unwrap();
    let renamed = current
        .iter()
        .find(|s| s.session_id() == original.session_id())
        .unwrap();
    assert_eq!(renamed.session_name().as_bytes(), b"renamed");
    let windows = fixture.server.snapshots::<WindowSnapshot>().unwrap();
    assert_eq!(windows.len(), 2);
    assert!(windows.iter().any(|w| w.window_id() == &peer.window()));
    assert_eq!(fixture.server.snapshots::<PaneSnapshot>().unwrap().len(), 2);
    assert!(
        fixture
            .server
            .snapshots::<ClientSnapshot>()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn hierarchy_panes_keep_their_window_link_placement() {
    use crate::blocking::{NewWindowOptions, Pane, SplitDirection};

    let fixture = Fixture::new();
    fixture.checked(["new-session", "-d", "-s", "borrower", "sleep 30"]);
    let origin = fixture.server.session("fixture").unwrap().unwrap();
    let borrower = fixture.server.session("borrower").unwrap().unwrap();
    let shared = origin
        .new_window(NewWindowOptions::new("shared").index(7).command("sleep 30"))
        .unwrap();
    shared.split(SplitDirection::Below).unwrap();
    let physical_panes = shared.panes().unwrap();
    let keys: Vec<_> = physical_panes.iter().map(Pane::key).collect();
    assert_eq!(keys.len(), 2);

    for index in [7, 8] {
        shared.link_to(&borrower, Some(index)).unwrap();
    }

    let tree = fixture.server.hierarchy().unwrap();
    for (session, indexes) in [(&origin, &[7][..]), (&borrower, &[7, 8][..])] {
        let branch = tree
            .iter()
            .find(|branch| branch.session.key() == session.key())
            .unwrap();
        let links: Vec<_> = branch
            .windows
            .iter()
            .filter(|built| built.window.key() == shared.key())
            .collect();
        assert_eq!(
            links
                .iter()
                .map(|built| built.window.index())
                .collect::<Vec<_>>(),
            indexes,
        );
        for built in links {
            assert_eq!(built.panes.iter().map(Pane::key).collect::<Vec<_>>(), keys);
            for pane in &built.panes {
                assert_eq!(pane.session_id(), session.id());
                assert_eq!(pane.window_index(), built.window.index());
                assert_eq!(pane.session().unwrap().unwrap().key(), session.key());
            }
        }
    }
}

#[test]
fn ordinary_commands_preserve_status_arguments_and_shared_request_ids() {
    use libtmux_core::{Command, CommandChain};

    let f = Fixture::new();
    let first = f
        .server
        .cmd(
            Command::new("set-buffer")
                .arg("-b")
                .arg("parity")
                .arg("--")
                .sensitive_arg("a;#"),
        )
        .unwrap();
    assert!(first.success());
    let show = Command::new("show-buffer").arg("-b").arg("parity");
    assert_eq!(f.server.cmd(show).unwrap().stdout(), b"a;#");
    let message = Command::new("display-message").arg("-p");
    let second = f
        .server
        .clone()
        .chain(CommandChain::new(message.clone().arg("first")).then(message.arg("second")))
        .unwrap();
    assert_eq!(second.stdout(), b"first\nsecond\n");
    assert!(second.request_id() > first.request_id());
    let failure = f
        .server
        .cmd(Command::new("show-buffer").arg("-b").arg("missing"))
        .unwrap();
    assert!(!failure.success());
    assert!(failure.refusal_for("show-buffer").is_some());
}

#[test]
fn windows_and_splits_share_typed_generation_bound_receipts() {
    use libtmux_core::{NewWindow, SplitDirection, SplitPane};
    let fixture = Fixture::new();
    let base = fixture
        .server
        .new_session(NewSession::new("receipts").size(120, 40))
        .unwrap();
    let window = fixture
        .server
        .new_window(
            &base.session_key(),
            NewWindow::new("literal#{window_id}").command("sleep 30"),
        )
        .unwrap();
    assert_eq!(window.generation(), base.generation());
    assert_eq!(window.session(), base.session());
    assert_eq!(
        fixture.server.observe_pane(window.pane().id()).unwrap(),
        *window.pane()
    );
    let name = fixture.checked([
        "display-message",
        "-p",
        "-t",
        window.window().as_ref(),
        "#{window_name}",
    ]);
    assert_eq!(name.stdout, b"literal#{window_id}\n");
    let pane = fixture
        .server
        .split_window(
            &window.window_key(),
            SplitPane::new(SplitDirection::Right).command("sleep 30"),
        )
        .unwrap();
    assert_eq!(pane.window(), window.window());
    assert_eq!(pane.generation(), window.generation());
    fixture.server.kill_created_pane(&pane).unwrap();
    let pane = fixture
        .server
        .split_pane(window.pane(), SplitDirection::Below)
        .unwrap();
    assert_eq!(pane.window(), window.window());
    fixture.server.kill_created_pane(&pane).unwrap();
    fixture.server.kill_created_window(&window).unwrap();
}

#[test]
fn an_index_collision_is_refused_without_discarding_a_prior_window_receipt() {
    let fixture = Fixture::new();
    let base = fixture.server.new_session("index-collision").unwrap();
    let error = fixture
        .server
        .new_window(
            &base.session_key(),
            libtmux_core::NewWindow::new("taken").index(0),
        )
        .unwrap_err();
    assert!(matches!(
        error.operation_error(),
        Some(Error::WindowIndexInUse { index: 0 })
    ));
    assert_eq!(error.kind(), crate::blocking::ErrorKind::Refused);
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Unknown)
    );
    assert!(error.creation_evidence().is_none());
    assert!(!error.is_transient());
    let diagnostic = error.to_string();
    assert!(diagnostic.contains("index 0 in use"));
    assert!(diagnostic.contains("status 1"));
    assert!(!diagnostic.contains("Some("));

    fixture.checked([
        "set-hook",
        "-g",
        "after-new-window",
        &format!("new-window -d -t {}:0", base.session()),
    ]);
    let error = fixture
        .server
        .new_window(&base.session_key(), "created-before-hook")
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    let window = error.created_window().unwrap();
    assert_eq!(
        fixture.server.observe_pane(window.pane().id()).unwrap(),
        *window.pane()
    );
    assert!(!matches!(
        error.operation_error(),
        Some(Error::WindowIndexInUse { .. })
    ));
    fixture.server.kill_created_window(window).unwrap();
}

#[test]
fn window_and_split_hook_failures_keep_their_typed_receipts() {
    use libtmux_core::{NewWindow, SplitDirection};
    let fixture = Fixture::new();
    let base = fixture
        .server
        .new_session(NewSession::new("hooks").size(120, 40))
        .unwrap();
    fixture.checked([
        "set-hook",
        "-g",
        "after-new-window",
        "select-pane -t %999999",
    ]);
    let error = fixture
        .server
        .new_window(
            &base.session_key(),
            NewWindow::new("created").command("sleep 30"),
        )
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    assert!(error.creation_receipt().is_none());
    let window = error.created_window().unwrap();
    assert_eq!(
        fixture.server.observe_pane(window.pane().id()).unwrap(),
        *window.pane()
    );
    fixture.checked(["set-hook", "-gu", "after-new-window"]);
    fixture.checked([
        "set-hook",
        "-g",
        "after-split-window",
        "select-pane -t %999999",
    ]);
    let error = fixture
        .server
        .split_pane(window.pane(), SplitDirection::Right)
        .unwrap_err();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    let pane = error.created_pane().unwrap();
    assert_eq!(pane.window(), window.window());
    fixture.server.kill_created_pane(pane).unwrap();
    fixture.server.kill_created_window(window).unwrap();
}

#[test]
fn cancelling_after_native_window_output_retains_the_receipt() {
    use libtmux_core::NewWindow;
    let fixture = Fixture::new();
    let base = fixture
        .server
        .new_session(NewSession::new("cancelled"))
        .unwrap();
    let wrapper = fixture.root.path().join("delayed-window");
    let witness = fixture.root.path().join("native-window-returned");
    std::fs::write(
        fixture.root.path().join("tmux-path"),
        fixture.executable.as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(&wrapper, b"#!/usr/bin/env python3\nimport os,sys,subprocess,time\nfrom pathlib import Path\nroot=Path(__file__).parent\nprogram=os.fsdecode((root/'tmux-path').read_bytes())\nif 'new-window' not in sys.argv[1:]: os.execvp(program,[program,*sys.argv[1:]])\nresult=subprocess.run([program,*sys.argv[1:]])\n(root/'native-window-returned').write_text(str(result.returncode))\nwhile True: time.sleep(1)\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server = fixture.server.clone().with_executable(wrapper);
    let cancellation = CancellationToken::default();
    let options = RequestOptions::default().cancellation(cancellation.clone());
    let cancel = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(4);
        while !witness.exists() {
            assert!(Instant::now() < end, "native creation did not return");
            std::thread::sleep(Duration::from_millis(5));
        }
        cancellation.cancel();
    });
    let error = server
        .new_window_with(
            &base.session_key(),
            NewWindow::new("cancelled-window").command("sleep 30"),
            options,
        )
        .unwrap_err();
    cancel.join().unwrap();
    assert_eq!(
        error.operation_effect(),
        Some(libtmux_core::Effect::Created)
    );
    let window = error.created_window().unwrap();
    assert_eq!(
        fixture.server.observe_pane(window.pane().id()).unwrap(),
        *window.pane()
    );
    fixture.server.kill_created_window(window).unwrap();
}

#[cfg(feature = "plan")]
#[test]
fn a_merged_plan_names_creation_without_proving_later_operations() {
    use crate::blocking::plan::{
        KillPane, NewSession, Outcome, Plan, Planner, SendKeys, SplitWindow,
    };

    let fixture = Fixture::new();
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new("merged-creation"));
    let pane = plan.add(SplitWindow::new(session.window()).focus());
    plan.add(KillPane::new(pane));
    plan.add(SendKeys::new(pane).text("unreachable").enter());
    let result = fixture.server.run_plan(&plan, Planner::Marked).unwrap();
    assert_eq!(result.operations().len(), 4);
    assert_eq!(result.operations()[1].outcome(), Outcome::Complete);
    assert!(result.operations()[1].value().is_some());
    for report in &result.operations()[2..] {
        assert_eq!(report.outcome(), Outcome::Unknown);
        assert!(report.value().is_none());
    }
    let step = result.steps().last().unwrap();
    assert_eq!(step.outcomes(), &[Outcome::Unknown; 2]);
    assert!(step.refusal().is_some());
    assert!(!result.is_complete());
}

#[cfg(feature = "plan")]
#[test]
fn blocking_handles_can_drive_a_shell_and_run_a_plan() -> Result<(), Box<dyn std::error::Error>> {
    use crate::blocking::plan::{CapturePane, Plan, Planner};
    use crate::blocking::{PaneWait, SplitDirection, SplitPane};

    let fixture = Fixture::new();
    let server = &fixture.server;
    let created = server.new_session("native-workflow")?;
    let session = server.inspect_session(&created)?;
    session.set_typed_option("mouse", true)?;
    assert_eq!(
        session.options()?.get("mouse"),
        Some(&crate::blocking::OptionValue::Flag(true))
    );
    let window = session.new_window("build")?;
    let split = SplitPane::new(SplitDirection::Below).command(
        "stty -echo; printf 'ready-for-input\\n'; IFS= read -r line; printf 'received=<%s>\\n' \"$line\"; exec sleep 30",
    );
    let pane = window.split(split)?;
    let within = Duration::from_secs(3);
    assert_eq!(
        pane.wait_for_text("ready-for-input", within)?,
        PaneWait::Arrived
    );
    pane.send_keys("Space")?;
    pane.send_key_names(["Enter"])?;
    assert_eq!(
        pane.wait_for_text("received=<Space>", within)?,
        PaneWait::Arrived
    );
    let lines = pane.capture()?;
    assert!(
        lines
            .iter()
            .any(|line| line.as_bytes() == b"received=<Space>")
    );
    let mut plan = Plan::new();
    plan.add(CapturePane::new(pane.id().clone()));
    let result = server.run_plan(&plan, Planner::Sequential)?;
    assert_eq!(result.operations().len(), 1);
    assert!(
        result.steps()[0]
            .stdout()
            .windows(16)
            .any(|part| part == b"received=<Space>")
    );
    server.kill_created_session(&created)?;
    assert!(server.session_by_id(&created.session())?.is_none());
    server.shutdown()?;
    Ok(())
}

#[test]
fn client_version_and_invalid_operands_need_no_daemon() {
    use crate::blocking::{Command as TmuxCommand, ObjectError};

    let fixture = Fixture::empty();
    let expected = Command::new(&fixture.executable)
        .arg("-V")
        .output()
        .unwrap();
    let version = fixture.server.cmd(TmuxCommand::new("-V")).unwrap();
    assert!(version.success());
    assert_eq!(version.stdout(), expected.stdout);
    let missing = fixture.server.clone().with_executable("/no-such-tmux");
    let err = missing
        .cmd(TmuxCommand::new("display-message").arg("unprintable\0value"))
        .unwrap_err();
    assert!(matches!(
        err,
        ObjectError::InvalidCommandInput {
            input: "tmux argument",
            ..
        }
    ));
    assert!(!err.to_string().contains("unprintable"));
    assert!(!fixture.root.path().join("s").exists());
}

#[test]
fn parked_channels_keep_a_signal_and_release_scoped_locks() -> Result<(), Box<dyn std::error::Error>>
{
    use crate::blocking::ChannelWait;
    let fixture = Fixture::new();
    let server = &fixture.server;
    let channel = "release #;native";
    assert_eq!(
        server.wait_for_channel(channel, Duration::from_millis(120))?,
        ChannelWait::TimedOut
    );
    server.signal_channel(channel)?;
    assert_eq!(
        server
            .clone()
            .wait_for_channel(channel, Duration::from_secs(2))?,
        ChannelWait::Signalled
    );
    assert_eq!(
        server.wait_for_channel(channel, Duration::from_millis(80))?,
        ChannelWait::TimedOut
    );
    let value = server.with_channel_lock("build", |_| Ok::<_, std::io::Error>(42))?;
    assert_eq!(value, 42);
    let body = server.with_channel_lock("build", |_| Err::<(), _>("body error"));
    assert!(matches!(
        body,
        Err(crate::blocking::ScopeError::Operation("body error"))
    ));
    server.lock_channel("build")?;
    server.unlock_channel("build")?;
    server.shutdown()?;
    assert!(
        server
            .wait_for_channel("closed", Duration::from_millis(50))
            .is_err()
    );
    Ok(())
}

#[test]
fn parked_limit_counts_a_kept_signal_and_late_lock_grants_are_released()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::blocking::{ChannelWait, DispatchLimits, ObjectError};
    let fixture = Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(&fixture.executable)
        .default_timeout(Duration::from_secs(3))
        .dispatch_limits(DispatchLimits::default().max_parked(1))
        .build()?
        .bound_to(fixture.server.generation()?)?;

    assert_eq!(
        server.wait_for_channel("first", Duration::from_secs(1))?,
        ChannelWait::TimedOut
    );
    assert!(matches!(
        server.wait_for_channel("second", Duration::from_secs(1)),
        Err(ObjectError::ParkedLimitExceeded { limit: 1 })
    ));
    server.signal_channel("first")?;
    assert_eq!(
        server.wait_for_channel("first", Duration::from_secs(1))?,
        ChannelWait::Signalled
    );
    fixture.server.lock_channel("held")?;
    assert!(matches!(
        server.lock_channel("held"),
        Err(ObjectError::Timeout { .. })
    ));
    fixture.server.unlock_channel("held")?;
    fixture.server.lock_channel("held")?;
    fixture.server.unlock_channel("held")?;
    server.shutdown()?;

    let unbounded = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(&fixture.executable)
        .default_timeout(Duration::MAX)
        .build()?;
    unbounded.signal_channel("ahead")?;
    assert_eq!(
        unbounded.wait_for_channel("ahead", Duration::MAX)?,
        ChannelWait::Signalled
    );
    unbounded.with_channel_lock("released", |_| Ok::<_, std::io::Error>(()))?;
    unbounded.shutdown()?;
    Ok(())
}

#[test]
fn bound_ordinary_requests_refuse_a_replacement_daemon() {
    let fixture = Fixture::new();
    let old = fixture
        .server
        .bound_to(fixture.server.generation().unwrap())
        .unwrap();
    fixture.stop();
    fixture.start();
    let current = fixture.server.new_session("replacement-session").unwrap();
    let results = [
        (
            "observation",
            old.observe_pane(current.pane().id()).is_err(),
        ),
        (
            "listing",
            old.snapshots::<libtmux_core::SessionSnapshot>().is_err(),
        ),
        (
            "capture",
            old.capture_with(current.pane(), RequestOptions::default())
                .is_err(),
        ),
        ("new session", old.new_session("wrong-daemon").is_err()),
        (
            "new window",
            old.new_window(&current.session_key(), "unwanted").is_err(),
        ),
        ("cleanup", old.kill_created_session(&current).is_err()),
    ];
    assert!(results.iter().all(|(_, refused)| *refused), "{results:?}");
    assert!(fixture.server.inspect_session(&current).is_ok());
}

#[test]
fn a_bound_ordinary_client_cannot_restart_its_daemon() {
    let fixture = Fixture::new();
    let old = fixture
        .server
        .bound_to(fixture.server.generation().unwrap())
        .unwrap();
    fixture.stop();
    assert!(old.new_session("unexpected-restart").is_err());
    assert!(
        !fixture
            .command()
            .arg("list-sessions")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[cfg(feature = "control-mode")]
#[test]
fn a_borrowed_route_cannot_create_a_session_on_a_replacement_daemon() {
    let fixture = Fixture::new();
    if !fixture
        .server
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        return;
    }
    let mode =
        crate::blocking::control::ControlMode::attach(&fixture.server, &"$0".parse().unwrap())
            .unwrap();
    let (sender, events) = mode.split();
    let routed = fixture.server.over_control_mode(&sender).unwrap();
    fixture.stop();
    fixture.start();
    assert!(routed.new_session("wrong-daemon").is_err());
    let sessions = fixture.checked(["list-sessions", "-F", "#{session_name}"]);
    assert_eq!(sessions.stdout, b"fixture\n");
    drop((sender, events));
}

fn failed_scope_acquisition(window_scope: bool, fail_cleanup: bool) {
    use std::cell::Cell;

    use crate::blocking::{NewWindow, ObjectError, ScopeError, SplitDirection, SplitPane};

    let fixture = Fixture::new();
    let server = &fixture.server;
    let created = server.new_session("keeper").unwrap();
    let session = server.inspect_session(&created).unwrap();
    let window = session.active_window().unwrap().unwrap();
    let (hook, failed_hook) = if window_scope {
        (
            "after-new-window",
            "kill-window -t keeper:scoped ; select-pane -t %4294967295",
        )
    } else {
        (
            "after-split-window",
            "kill-pane -t keeper:0.1 ; select-pane -t %4294967295",
        )
    };
    server
        .set_hook(
            hook,
            if fail_cleanup {
                failed_hook
            } else {
                "select-pane -t %4294967295"
            },
        )
        .unwrap();
    let called = Cell::new(false);
    let result = if window_scope {
        session.with_window(NewWindow::new("scoped").command("exec sleep 30"), |_| {
            called.set(true);
            Ok::<(), std::convert::Infallible>(())
        })
    } else {
        window.with_pane(
            SplitPane::new(SplitDirection::Below).command("exec sleep 30"),
            |_| {
                called.set(true);
                Ok::<(), std::convert::Infallible>(())
            },
        )
    };
    server.unset_hook(hook).unwrap();
    let windows = session.windows().unwrap();
    let panes = window.panes().unwrap();
    assert!(!called.get(), "failed acquisition never calls the body");
    let ScopeError::Creation(error) = result.unwrap_err() else {
        panic!("the acquisition failure is retained");
    };
    let primary = if fail_cleanup {
        let ObjectError::OperationAndCleanup { primary, cleanup } = &error else {
            panic!("creation and cleanup failures must both survive: {error:?}");
        };
        assert!(matches!(
            cleanup.operation_error(),
            Some(Error::Command {
                operation: CommandKind::KillWindow | CommandKind::KillPane,
                status: Some(1),
                ..
            })
        ));
        primary.as_ref()
    } else {
        &error
    };
    if window_scope {
        assert!(primary.created_window().is_some());
    } else {
        assert!(primary.created_pane().is_some());
    }
    assert_eq!(windows.len(), 1, "the acknowledged scoped window is killed");
    assert_eq!(panes.len(), 1, "the acknowledged scoped pane is killed");
}

#[test]
fn failed_window_scope_acquisition_cleans_its_receipt() {
    failed_scope_acquisition(true, false);
}

#[test]
fn failed_pane_scope_acquisition_cleans_its_receipt() {
    failed_scope_acquisition(false, false);
}

#[test]
fn failed_window_scope_acquisition_retains_a_cleanup_failure() {
    failed_scope_acquisition(true, true);
}

#[test]
fn failed_pane_scope_acquisition_retains_a_cleanup_failure() {
    failed_scope_acquisition(false, true);
}

fn failed_scope_acquisition_refuses_a_replacement(window_scope: bool) {
    use crate::blocking::{NewWindow, ObjectError, ScopeError, SplitDirection, SplitPane};

    let fixture = Fixture::new();
    let original = fixture.server.new_session("original").unwrap();
    let executable = fixture.root.path().join("scope-client");
    std::fs::write(
        fixture.root.path().join("tmux-path"),
        fixture.executable.as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(&executable, b"#!/usr/bin/env python3\nimport os,sys,subprocess,time\nfrom pathlib import Path\nroot=Path(__file__).parent\nprogram=os.fsdecode((root/'tmux-path').read_bytes())\nif not any(arg in sys.argv[1:] for arg in ('new-window','split-window')):\n os.execvp(program,[program,*sys.argv[1:]])\nresult=subprocess.run([program,*sys.argv[1:]])\n(root/'created').write_text(str(result.returncode))\nwhile not (root/'release').exists(): time.sleep(0.001)\nsys.exit(result.returncode)\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let client = Server::at(fixture.server.socket_path())
        .unwrap()
        .with_executable(executable);
    let session = client.inspect_session(&original).unwrap();
    let window = session.active_window().unwrap().unwrap();
    let hook = if window_scope {
        "after-new-window"
    } else {
        "after-split-window"
    };
    fixture
        .server
        .set_hook(hook, "select-pane -t %4294967295")
        .unwrap();

    let (result, replacement, replacement_window) = std::thread::scope(|threads| {
        let worker = threads.spawn(|| {
            if window_scope {
                session.with_window(NewWindow::new("scoped").command("exec sleep 30"), |_| {
                    Ok::<(), std::convert::Infallible>(())
                })
            } else {
                window.with_pane(
                    SplitPane::new(SplitDirection::Below).command("exec sleep 30"),
                    |_| Ok::<(), std::convert::Infallible>(()),
                )
            }
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !fixture.root.path().join("created").exists() {
            if Instant::now() >= deadline {
                std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
                panic!("the native client must acknowledge creation before replacement");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        fixture.stop();
        fixture.start();
        let current = fixture.server.new_session("replacement").unwrap();
        let (replacement, replacement_window) = if window_scope {
            let created = fixture.server.new_session("reused-window").unwrap();
            (created.pane().clone(), created.window())
        } else {
            let created = fixture
                .server
                .split_window(&current.window_key(), SplitDirection::Below)
                .unwrap();
            (created.pane().clone(), created.window())
        };
        std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
        (worker.join().unwrap(), replacement, replacement_window)
    });
    assert!(
        fixture.server.capture(&replacement).is_ok(),
        "the replacement survives stale cleanup"
    );
    let ScopeError::Creation(ObjectError::OperationAndCleanup { primary, .. }) =
        result.unwrap_err()
    else {
        panic!("both the old acquisition and refused stale cleanup are retained");
    };
    if window_scope {
        let receipt = primary.created_window().unwrap();
        assert_eq!(receipt.window(), replacement_window);
        assert_ne!(receipt.generation(), replacement.generation());
    } else {
        let receipt = primary.created_pane().unwrap();
        assert_eq!(receipt.pane().id(), replacement.id());
        assert_ne!(receipt.generation(), replacement.generation());
    }
}

#[test]
fn failed_window_scope_acquisition_cannot_kill_a_replacement() {
    failed_scope_acquisition_refuses_a_replacement(true);
}

#[test]
fn failed_pane_scope_acquisition_cannot_kill_a_replacement() {
    failed_scope_acquisition_refuses_a_replacement(false);
}
