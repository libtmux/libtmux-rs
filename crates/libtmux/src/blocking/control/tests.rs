use super::*;
use crate::blocking::native_contracts::Fixture;
use crate::blocking::{CancellationToken, RequestTimeout};
use libtmux_core::Effect;

pub(super) fn managed() -> Option<(Fixture, ControlMode)> {
    let fixture = Fixture::new();
    let output = fixture.checked(["display-message", "-p", "#{version}"]);
    let version = libtmux_core::TmuxVersion::parse_output(
        format!("tmux {}", String::from_utf8(output.stdout).unwrap()).as_bytes(),
    )
    .unwrap();
    if !version.managed_control_eligible(true) {
        return None;
    }
    let mode = ControlMode::attach_raw(&fixture.server, &"$0".parse().unwrap()).unwrap();
    Some((fixture, mode))
}

fn terminal_fault(error: &crate::blocking::Error) -> Option<ControlFault> {
    match error {
        crate::blocking::Error::ControlProtocol { fault } => Some(*fault),
        crate::blocking::Error::OperationFailure { source, .. }
        | crate::blocking::Error::OperationCleanupPending { source } => terminal_fault(source),
        crate::blocking::Error::OperationAndCleanup { primary, .. } => terminal_fault(primary),
        _ => None,
    }
}

#[test]
fn raw_reply_options_inherit_connection_deadline_and_wire_ceiling() {
    let fixture = Fixture::new();
    if !fixture
        .server
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        return;
    }
    let ceiling = 2 * 1024 * 1024;
    let limits = ControlLimits {
        max_line_bytes: ceiling + 4096,
        max_reply_bytes: ceiling,
        ..ControlLimits::default()
    };
    let options = RequestOptions::default().cancellation(CancellationToken::default());
    let mode = ControlMode::attach_with_options(
        &fixture.server,
        &"$0".parse().unwrap(),
        limits,
        options.clone(),
    )
    .unwrap();
    let display = |text: &str| Command::new("display-message").arg("-p").arg(text);
    let text = "x".repeat(1024 * 1024 + 1024);
    let reply = mode
        .sender
        .send_raw_with(display(&text), options.clone())
        .unwrap();
    assert_eq!(
        reply.blocks()[0].output().strip_suffix(b"\n"),
        Some(text.as_bytes())
    );

    let mode = mode.reply_timeout(Duration::ZERO);
    let error = mode
        .sender
        .send_raw_with(display("refused"), options.clone())
        .unwrap_err();
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(matches!(
        std::error::Error::source(&error)
            .and_then(|source| source.downcast_ref::<libtmux_core::Error>()),
        Some(libtmux_core::Error::BeforeSpawn),
    ));
    let timeout = RequestTimeout::After(Duration::from_secs(5));
    let reply = mode
        .sender
        .send_raw_with(display("explicit"), options.clone().timeout(timeout))
        .unwrap();
    assert_eq!(reply.blocks()[0].output(), b"explicit\n");

    let mode = mode.reply_timeout(Duration::from_secs(5));
    let text = "x".repeat(ceiling + 1);
    let error = mode
        .sender
        .send_raw_with(display(&text), options)
        .unwrap_err();
    assert_eq!(
        error.fault(),
        Some(ControlFault::ReplyLimit { limit: ceiling })
    );
    assert_eq!(
        terminal_fault(&mode.shutdown().unwrap_err()),
        Some(ControlFault::ReplyLimit { limit: ceiling })
    );
}

#[test]
fn ordinary_close_preserves_attached_control_and_refuses_new_qualification() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    fixture.server.close_ordinary().unwrap();
    let reply = mode
        .send_raw(
            Command::new("display-message")
                .arg("-p")
                .arg("still attached"),
        )
        .unwrap();
    assert_eq!(reply.blocks()[0].output(), b"still attached\n");
    let error =
        ControlMode::attach_raw(&fixture.server.clone(), &"$0".parse().unwrap()).unwrap_err();
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(matches!(
        std::error::Error::source(&error)
            .and_then(|source| source.downcast_ref::<libtmux_core::Error>()),
        Some(libtmux_core::Error::Closed)
    ));
    fixture.server.close_ordinary().unwrap();
    mode.shutdown().unwrap();
}

#[test]
fn initial_control_probe_waits_for_a_busy_executable() {
    let fixture = ProtocolFixture::new("ordinary");
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .open(fixture.server.tmux_executable())
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        drop(writer);
    });
    let result = ControlMode::attach_raw(&fixture.server, &"$0".parse().unwrap());
    release.join().unwrap();
    result
        .expect("probe runs once the writer closes")
        .shutdown()
        .unwrap();
}

#[test]
fn pinned_client_qualification_retries_pre_exec_busy_until_the_deadline() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new();
    let dir = crate::fixture::directory().unwrap();
    let real_tmux = fixture
        .server
        .core
        .config
        .launch
        .resolved_executable()
        .unwrap();
    let wrapper = dir.path().join("tmux");
    let quoted = real_tmux.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(&wrapper, format!("#!/bin/sh\nexec '{quoted}' \"$@\"\n")).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let launch = crate::blocking::internal::launch::LaunchContext::new(&wrapper)
        .with_current_dir(dir.path());
    let endpoint = pin::PinnedEndpoint::new(fixture.server.socket_path(), &launch).unwrap();
    std::fs::set_permissions(
        endpoint.executable(),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let writer = std::fs::File::options()
        .write(true)
        .open(endpoint.executable())
        .unwrap();
    std::fs::set_permissions(
        endpoint.executable(),
        std::fs::Permissions::from_mode(0o500),
    )
    .unwrap();
    let pinned = Server::from_core(Arc::new(fixture.server.core.pinned(
        endpoint.socket(),
        endpoint.executable().as_os_str(),
        endpoint.arg0(),
    )));
    let options = pinned
        .request_options(
            RequestOptions::default().timeout(RequestTimeout::After(Duration::from_millis(30))),
        )
        .unwrap();
    let error = qualify_client(&pinned, &options, endpoint.wrapper()).unwrap_err();
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(
        matches!(
            std::error::Error::source(&error)
                .and_then(|source| source.downcast_ref::<libtmux_core::Error>()),
            Some(libtmux_core::Error::BeforeSpawn)
        ),
        "{error:?}"
    );
    drop(writer);
    qualify_client(
        &pinned,
        &pinned.request_options(RequestOptions::default()).unwrap(),
        endpoint.wrapper(),
    )
    .unwrap();
}

#[test]
fn native_attachment_keeps_session_environment() {
    const VARIABLE: &str = "LIBTMUX_TEST_CONTROL_ENVIRONMENT";
    const ABSENT: &str = "LIBTMUX_TEST_CONTROL_ABSENT";

    if std::env::var_os(VARIABLE).as_deref() != Some(std::ffi::OsStr::new("caller")) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "blocking::control::tests::native_attachment_keeps_session_environment",
            ])
            .env(VARIABLE, "caller")
            .env_remove(ABSENT)
            .output()
            .unwrap();
        assert!(output.status.success(), "controlled attachment: {output:?}");
        // A renamed test matches nothing and still exits 0.
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed"),
            "controlled attachment ran: {output:?}"
        );
        return;
    }

    let fixture = Fixture::new();
    let output = fixture.checked(["display-message", "-p", "#{version}"]);
    let version = libtmux_core::TmuxVersion::parse_output(
        format!("tmux {}", String::from_utf8(output.stdout).unwrap()).as_bytes(),
    )
    .unwrap();
    if !version.managed_control_eligible(true) {
        return;
    }
    fixture.checked([
        "set-option",
        "-t",
        "$0",
        "update-environment",
        &format!("{VARIABLE} {ABSENT}"),
    ]);
    for name in [VARIABLE, ABSENT] {
        fixture.checked(["set-environment", "-t", "$0", name, "session"]);
    }
    let mode = ControlMode::attach_raw(&fixture.server, &"$0".parse().unwrap()).unwrap();
    assert_eq!(
        fixture
            .checked(["show-environment", "-t", "$0", VARIABLE])
            .stdout,
        b"LIBTMUX_TEST_CONTROL_ENVIRONMENT=session\n"
    );
    assert_eq!(
        fixture
            .checked(["show-environment", "-t", "$0", ABSENT])
            .stdout,
        b"LIBTMUX_TEST_CONTROL_ABSENT=session\n"
    );
    mode.shutdown().unwrap();
}

#[test]
fn native_attachment_challenges_identity_and_drains_controlled_nested_hooks() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    assert!(mode.sender.shared.lock().tracker.is_qualified());
    fixture.checked([
        "set-hook",
        "-g",
        "after-capture-pane",
        "if-shell -F 1 'display-message -p outer ; display-message -p inner'",
    ]);
    let reply = mode
        .send_raw(Command::new("capture-pane").arg("-b").arg("private"))
        .unwrap();
    assert!(reply.succeeded());
    assert_eq!(reply.blocks().len(), 1);
    assert!(reply.blocks()[0].output().is_empty());
    let failed = mode
        .send_raw(Command::new("select-pane").arg("-t").arg("%4294967295"))
        .unwrap();
    assert!(!failed.succeeded());
    let next = mode
        .send_raw(Command::new("display-message").arg("-p").arg("next"))
        .unwrap();
    assert_eq!(next.blocks()[0].output(), b"next\n");
    mode.shutdown().unwrap();
}

#[test]
fn notification_shaped_hook_payload_is_not_a_flow_notification() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    mode.sender.shared.lock().tracker.discard_notices();
    fixture.checked([
        "set-hook",
        "-g",
        "after-capture-pane",
        "display-message -pl '%pause %0'",
    ]);
    let reply = mode
        .send_raw(Command::new("capture-pane").arg("-b").arg("private"))
        .unwrap();
    assert!(reply.succeeded());
    assert_eq!(reply.blocks().len(), 1);
    assert!(reply.blocks()[0].output().is_empty());
    let mut state = mode.sender.shared.lock();
    while let Some(notice) = state.tracker.next_notice() {
        assert!(!matches!(
            notice,
            ControlNotice::Event(Event::Paused { .. })
        ));
    }
    drop(state);
    mode.shutdown().unwrap();
}

#[test]
fn normal_remote_exit_is_the_last_notice() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    let (_sender, mut events) = mode.split();
    fixture.checked(["detach-client", "-s", "$0"]);
    let mut saw_exit = false;
    for notice in events.by_ref() {
        let notice = notice.unwrap();
        assert!(!saw_exit, "a notice arrived after %exit");
        saw_exit = matches!(notice, Event::Exit { .. });
    }
    assert!(saw_exit);
    assert!(events.next().is_none());
    assert!(events.next_event().is_none());
    assert!(events.next().is_none());
    events.shutdown().unwrap();
}

#[test]
fn buffered_output_precedes_a_remote_exit_after_the_child_exits() {
    let fixture = ProtocolFixture::new("buffered-exit");
    let (_sender, mut events) = fixture.attach(ControlLimits::default()).split();
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    let mut bytes = Vec::new();
    let mut saw_exit = false;
    while let Some(notice) = events.next_event() {
        match notice.unwrap() {
            Event::Output { bytes: chunk, .. } => bytes.extend(chunk),
            Event::Exit { .. } => saw_exit = true,
            _ => {}
        }
    }
    assert_eq!(bytes, vec![b'x'; 32 * 1024]);
    assert!(saw_exit);
}

#[test]
fn buffered_output_precedes_one_abnormal_eof_error() {
    let fixture = ProtocolFixture::new("buffered-eof");
    let (_sender, mut events) = fixture.attach(ControlLimits::default()).split();
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while events.shared.lock().cleanup.is_none() {
        assert!(
            Instant::now() < deadline,
            "the producer finishes before iteration"
        );
        std::thread::sleep(INTERVAL);
    }
    let mut bytes = Vec::new();
    loop {
        match events.next() {
            Some(Ok(Event::Output { pane, bytes: chunk })) => {
                assert_eq!(pane.as_ref(), "%3");
                bytes.extend(chunk);
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                assert_eq!(terminal_fault(&error), Some(ControlFault::Disconnected));
                break;
            }
            None => panic!("an abnormal EOF must report its terminal error"),
        }
    }
    let expected = [b"before-abnormal-eof:".as_slice(), &vec![b'x'; 32 * 1024]].concat();
    assert!(
        bytes == expected,
        "buffered output missing or changed ({} of {} bytes)",
        bytes.len(),
        expected.len()
    );
    assert!(events.next().is_none());
    assert!(events.next_event().is_none());
    assert!(events.next().is_none());
    events.shutdown().unwrap();
    #[cfg(target_os = "linux")]
    fixture.reaped();
}

#[test]
fn an_idle_eof_yields_one_terminal_error() {
    let fixture = ProtocolFixture::new("ordinary");
    let mode = fixture.attach(ControlLimits::default());
    let (_sender, mut events) = mode.split();
    let pid: i32 = std::fs::read_to_string(fixture.root.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(pid).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
    loop {
        match events.next() {
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                assert_eq!(terminal_fault(&error), Some(ControlFault::Disconnected));
                break;
            }
            None => panic!("unexpected EOF needs a terminal error"),
        }
    }
    assert!(events.next().is_none());
    assert!(events.next_event().is_none());
    assert!(events.next().is_none());
    events.shutdown().unwrap();
}

#[test]
fn cancellation_drains_its_place_before_later_submission() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    fixture.checked(["wait-for", "-L", "private-drain"]);
    fixture.checked([
        "set-hook",
        "-g",
        "after-capture-pane",
        "wait-for -L private-drain",
    ]);
    let (sender, _events) = mode.split();
    let clone = sender.clone();
    let cancellation = CancellationToken::default();
    let options = RequestOptions::default().cancellation(cancellation.clone());
    let task = std::thread::spawn(move || {
        clone.send_with(
            Command::new("capture-pane")
                .arg("-b")
                .arg("private-drain-buffer"),
            options,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let buffers = fixture.checked(["list-buffers", "-F", "#{buffer_name}"]);
        if buffers
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|name| name == b"private-drain-buffer")
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(INTERVAL);
    }
    cancellation.cancel();
    let error = task.join().unwrap().unwrap_err();
    assert_eq!(error.effect(), Effect::Unknown);
    fixture.checked(["wait-for", "-U", "private-drain"]);
    let next = sender
        .send_raw(Command::new("display-message").arg("-p").arg("later"))
        .unwrap();
    assert_eq!(next.blocks()[0].output(), b"later\n");
    sender.shutdown().unwrap();
}

#[test]
fn cancelled_unsubmitted_request_cannot_reach_the_connection() {
    let Some((_fixture, mode)) = managed() else {
        return;
    };
    let cancellation = CancellationToken::default();
    cancellation.cancel();
    let options = RequestOptions::default().cancellation(cancellation);
    let error = mode
        .sender
        .send_with(
            Command::new("display-message").arg("-p").arg("refused"),
            options,
        )
        .unwrap_err();
    assert_eq!(error.effect(), Effect::NotSubmitted);
    mode.shutdown().unwrap();
}

#[test]
fn managed_control_accepts_a_compatible_client_older_than_the_daemon_floor() {
    let Some(client) = std::env::var_os("LIBTMUX_TEST_CONTROL_CLIENT") else {
        assert!(
            !std::env::var("LIBTMUX_REQUIRE_NATIVE")
                .unwrap_or_default()
                .split(',')
                .any(|name| name == "LIBTMUX_TEST_CONTROL_CLIENT")
        );
        return;
    };
    let fixture = Fixture::new();
    let binary = std::process::Command::new(&client)
        .arg("-V")
        .output()
        .unwrap();
    let version = libtmux_core::TmuxVersion::parse_output(&binary.stdout).unwrap();
    assert!(
        !version.managed_control_eligible(true),
        "the test needs an older client"
    );
    let transport = fixture.server.clone().with_executable(client);
    let mode = ControlMode::attach_raw(&transport, &"$0".parse().unwrap()).unwrap();
    let routed = transport.over_control_mode(&mode.sender).unwrap();
    assert_eq!(routed.capabilities().unwrap().tmux_version(), &version);
    assert_eq!(&routed.daemon_version().unwrap(), mode.sender.version());
    let reply = mode
        .send_raw(
            Command::new("display-message")
                .arg("-p")
                .arg("#{session_id}"),
        )
        .unwrap();
    assert_eq!(reply.blocks()[0].output(), b"$0\n");
    mode.shutdown().unwrap();
}

#[test]
fn managed_control_refuses_the_ordinary_supported_floor() {
    let fixture = Fixture::new();
    let output = fixture.checked(["display-message", "-p", "#{version}"]);
    let version = libtmux_core::TmuxVersion::parse_output(
        format!("tmux {}", String::from_utf8(output.stdout).unwrap()).as_bytes(),
    )
    .unwrap();
    if version.managed_control_eligible(true) {
        return;
    }
    let error = ControlMode::attach_raw(&fixture.server, &"$0".parse().unwrap()).unwrap_err();
    assert_eq!(error.effect(), Effect::NotSubmitted);
}

#[test]
fn control_input_rejects_record_boundaries_nul_and_non_utf8_operands() {
    use std::os::unix::ffi::OsStringExt as _;
    for bytes in [
        b"before\nafter".as_slice(),
        b"before\rafter",
        b"before\0after",
        b"before\xffafter",
    ] {
        let command = Command::new("set-environment")
            .arg("-g")
            .arg("VALUE")
            .sensitive_arg(std::ffi::OsString::from_vec(bytes.to_vec()));
        let error = wire(&command, CreationNonce::from_bytes([0x33; 16]), 1024).unwrap_err();
        assert_eq!(error.fault(), Some(ControlFault::InvalidCommand));
        assert_eq!(error.effect(), Effect::NotSubmitted);
    }
}

#[test]
fn bounded_notices_preserve_private_qualification_and_pause_gaps() {
    let fixture = Fixture::new();
    let identity = probe(
        &fixture.server,
        "$0".parse().unwrap(),
        &fixture
            .server
            .request_options(RequestOptions::default())
            .unwrap(),
        None,
    );
    if identity.is_err() {
        return;
    }
    let mode = ControlMode::attach_raw_with_limits(
        &fixture.server,
        &"$0".parse().unwrap(),
        ControlLimits {
            max_events: 0,
            max_event_bytes: 0,
            ..ControlLimits::default()
        },
    )
    .unwrap();
    mode.sender.pause_pane("%0".parse().unwrap()).unwrap();
    let reply = mode
        .send_raw(Command::new("display-message").arg("-p").arg("unblocked"))
        .unwrap();
    assert_eq!(reply.blocks()[0].output(), b"unblocked\n");
    assert!(matches!(
        mode.sender.shared.lock().tracker.next_notice(),
        Some(ControlNotice::Gap {
            included_pause: true,
            ..
        })
    ));
    mode.sender.continue_pane("%0".parse().unwrap()).unwrap();
    mode.shutdown().unwrap();
}

pub(super) struct ProtocolFixture {
    pub(super) root: tempfile::TempDir,
    _socket: std::os::unix::net::UnixListener,
    pub(super) server: Server,
}

#[test]
fn public_unshareable_commands_are_refused_before_admission() {
    let fixture = ProtocolFixture::new("ordinary");
    let mode = fixture.attach(ControlLimits::default());
    for (command, refusal) in [
        (
            Command::new("if-shell")
                .arg("true")
                .arg("display-message -p unowned"),
            ControlCommandRefusal::BlockingCommand,
        ),
        (
            Command::new("run-shell").arg("-b").arg("printf unowned"),
            ControlCommandRefusal::UnrepresentableCommand,
        ),
        (
            Command::new("wait-for").arg("-L").arg("unowned"),
            ControlCommandRefusal::BlockingCommand,
        ),
        (
            Command::new("capture-pane").arg("-p"),
            ControlCommandRefusal::UnrepresentableCommand,
        ),
        (
            Command::new("display-message")
                .arg("-p")
                .arg("#{pane_title}"),
            ControlCommandRefusal::UnrepresentableCommand,
        ),
        (
            Command::new("refresh-client")
                .arg("-B")
                .arg("bad name::#{pane_id}"),
            ControlCommandRefusal::InvalidSubscriptionName,
        ),
        (
            Command::new("unqualified-alias"),
            ControlCommandRefusal::UnrepresentableCommand,
        ),
    ] {
        let error = mode.send_raw(command).unwrap_err();
        assert_eq!(error.effect(), Effect::NotSubmitted);
        assert_eq!(error.policy_refusal(), Some(refusal));
        assert_eq!(
            mode.sender.shared.available.load(Ordering::Acquire),
            mode.sender.shared.limits.max_pending_requests
        );
    }
    assert!(!fixture.root.path().join("submitted").exists());
    assert!(
        mode.send_raw(Command::new("display-message").arg("-p").arg("safe"))
            .unwrap()
            .succeeded()
    );
    assert!(fixture.root.path().join("submitted").exists());
    mode.shutdown().unwrap();
}

#[test]
fn public_control_renders_and_bounds_bytes_before_semantic_policy() {
    let fixture = ProtocolFixture::new("ordinary");
    let mode = fixture.attach(ControlLimits {
        max_line_bytes: 256,
        ..ControlLimits::default()
    });
    for (command, fault) in [
        (
            Command::new("if-shell").arg("line\nseparator"),
            ControlFault::InvalidCommand,
        ),
        (
            Command::new("if-shell").arg("x".repeat(256)),
            ControlFault::CommandLimit { limit: 256 },
        ),
        (
            Command::new("display-message")
                .arg("-p")
                .arg("\\".repeat(120)),
            ControlFault::CommandLimit { limit: 256 },
        ),
    ] {
        let error = mode.send_raw(command).unwrap_err();
        assert_eq!(error.effect(), Effect::NotSubmitted);
        assert_eq!(error.fault(), Some(fault));
        assert_eq!(error.policy_refusal(), None);
    }
    assert!(!fixture.root.path().join("submitted").exists());
    mode.shutdown().unwrap();
}

impl ProtocolFixture {
    pub(super) fn new(scenario: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::fixture::directory().unwrap();
        let socket = std::os::unix::net::UnixListener::bind(root.path().join("s")).unwrap();
        let executable = root.path().join("protocol-client");
        let source = PROTOCOL_FIXTURE
            .replace("@ROOT@", root.path().to_str().unwrap())
            .replace("@SCENARIO@", scenario);
        std::fs::write(&executable, source).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let server = Server::at(root.path().join("s"))
            .unwrap()
            .with_executable(executable);
        Self {
            root,
            _socket: socket,
            server,
        }
    }

    pub(super) fn attach(&self, limits: ControlLimits) -> ControlMode {
        ControlMode::attach_raw_with_limits(&self.server, &"$0".parse().unwrap(), limits).unwrap()
    }

    fn wait_for(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.root.path().join(name).exists() {
            assert!(Instant::now() < deadline, "missing fixture marker {name}");
            std::thread::sleep(INTERVAL);
        }
    }

    #[cfg(target_os = "linux")]
    fn reaped(&self) {
        let pid = std::fs::read_to_string(self.root.path().join("pid")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::path::Path::new("/proc").join(pid.trim()).exists() {
            assert!(Instant::now() < deadline, "control child was not reaped");
            std::thread::sleep(INTERVAL);
        }
    }
}

#[test]
fn cancelled_reply_flood_still_closes_at_the_original_byte_limit() {
    let fixture = ProtocolFixture::new("flood");
    let mode = fixture.attach(ControlLimits::default());
    let cancellation = CancellationToken::default();
    let options = RequestOptions::default()
        .max_stdout_bytes(512)
        .cancellation(cancellation.clone());
    let sender = mode.sender.clone();
    let task = std::thread::spawn(move || {
        sender.send_with(
            Command::new("display-message").arg("-p").arg("safe"),
            options,
        )
    });
    fixture.wait_for("started");
    cancellation.cancel();
    assert_eq!(task.join().unwrap().unwrap_err().effect(), Effect::Unknown);
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !mode.sender.shared.stop.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(INTERVAL);
    }
    let error = mode.shutdown().unwrap_err();
    assert_eq!(
        terminal_fault(&error),
        Some(ControlFault::ReplyLimit { limit: 512 })
    );
    #[cfg(target_os = "linux")]
    fixture.reaped();
}

#[test]
fn partial_writes_cancel_then_close_and_reap_without_replay() {
    let fixture = ProtocolFixture::new("stall-writes");
    let mode = fixture.attach(ControlLimits {
        drain_timeout: Duration::from_millis(60),
        ..ControlLimits::default()
    });
    let cancellation = CancellationToken::default();
    let options = RequestOptions::default().cancellation(cancellation.clone());
    let sender = mode.sender.clone();
    let task = std::thread::spawn(move || {
        sender.send_with(
            Command::new("display-message")
                .arg("-p")
                .arg("x".repeat(512 * 1024)),
            options,
        )
    });
    fixture.wait_for("started");
    cancellation.cancel();
    assert_eq!(task.join().unwrap().unwrap_err().effect(), Effect::Unknown);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !mode.sender.shared.stop.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(INTERVAL);
    }
    assert_eq!(
        terminal_fault(&mode.shutdown().unwrap_err()),
        Some(ControlFault::Deadline)
    );
    #[cfg(target_os = "linux")]
    fixture.reaped();
}

#[test]
fn last_handle_drop_stops_the_owned_client() {
    let fixture = ProtocolFixture::new("ordinary");
    let mode = fixture.attach(ControlLimits::default());
    let shared = Arc::clone(&mode.sender.shared);
    let (sender, events) = mode.split();
    drop(events);
    assert_eq!(
        sender
            .send_raw(Command::new("display-message").arg("-p").arg("safe"))
            .unwrap()
            .blocks()[0]
            .output(),
        b"OK\n"
    );
    drop(sender);
    shared.shutdown().unwrap();
    #[cfg(target_os = "linux")]
    fixture.reaped();
}

#[test]
fn failed_attached_identity_never_exposes_a_sender() {
    let fixture = ProtocolFixture::new("wrong-generation");
    let error = ControlMode::attach_raw(&fixture.server, &"$0".parse().unwrap()).unwrap_err();
    assert_eq!(error.fault(), Some(ControlFault::InvalidChallenge));
    assert_eq!(error.effect(), Effect::NotSubmitted);
    #[cfg(target_os = "linux")]
    fixture.reaped();
}

#[test]
fn queued_cancellation_retains_admission_until_it_is_proved_unsubmitted() {
    queued_cancellation(false);
}

#[test]
fn discarded_queued_cancellation_releases_admission_before_reporting() {
    queued_cancellation(true);
}

fn queued_cancellation(gate_cancelled: bool) {
    let fixture = ProtocolFixture::new("park");
    let mode = fixture.attach(ControlLimits {
        max_pending_requests: 2,
        ..ControlLimits::default()
    });
    let (reached, dropped) = mpsc::sync_channel(1);
    let (release, resumed) = mpsc::sync_channel(1);
    let mut gate = Some(RequestCompletionGate {
        reached,
        release: resumed,
    });
    if !gate_cancelled {
        *mode.sender.shared.request_completion_gate.lock().unwrap() = gate.take();
    }
    let first = mode.sender.clone();
    let active = std::thread::spawn(move || {
        first.send_raw(Command::new("display-message").arg("-p").arg("park"))
    });
    fixture.wait_for("started");
    if gate_cancelled {
        *mode.sender.shared.request_completion_gate.lock().unwrap() = gate.take();
    }
    let cancellation = CancellationToken::default();
    let options = RequestOptions::default().cancellation(cancellation.clone());
    let second = mode.sender.clone();
    let queued = std::thread::spawn(move || {
        second.send_with(
            Command::new("display-message")
                .arg("-p")
                .arg("must-not-run"),
            options,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while mode.sender.shared.available.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(INTERVAL);
    }
    let full = mode
        .sender
        .send_with(
            Command::new("display-message")
                .arg("-p")
                .arg("over-capacity"),
            RequestOptions::default().timeout(RequestTimeout::After(Duration::from_millis(20))),
        )
        .unwrap_err();
    assert_eq!(full.effect(), Effect::NotSubmitted);
    assert!(matches!(
        std::error::Error::source(&full)
            .and_then(|source| source.downcast_ref::<libtmux_core::Error>()),
        Some(libtmux_core::Error::BeforeSpawn)
    ));
    cancellation.cancel();
    assert_eq!(
        queued.join().unwrap().unwrap_err().effect(),
        Effect::NotSubmitted
    );
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    assert!(active.join().unwrap().unwrap().succeeded());
    dropped.recv_timeout(Duration::from_secs(2)).unwrap();
    let available = mode.sender.shared.available.load(Ordering::Acquire);
    release.send(()).unwrap();
    assert_eq!(
        available,
        if gate_cancelled { 2 } else { 1 },
        "a reported completion has released its own admission slot"
    );
    assert_eq!(
        mode.send_raw(Command::new("display-message").arg("-p").arg("later"))
            .unwrap()
            .blocks()[0]
            .output(),
        b"OK\n"
    );
    assert!(!fixture.root.path().join("unexpected").exists());
    mode.shutdown().unwrap();
}

const PROTOCOL_FIXTURE: &str = r#"#!/usr/bin/python3
import os
import re
import sys
import time
from pathlib import Path

root = Path('@ROOT@')
scenario = '@SCENARIO@'
if '-V' in sys.argv:
    print('tmux 3.8')
    sys.exit(0)
if 'attach-session' not in sys.argv:
    probe = sys.argv[-1]
    if probe.startswith('libtmux-version-'):
        report = probe.replace('#{version}', '3.8')
    elif probe.startswith('libtmux-generation:'):
        report = probe.replace('#{pid},#{start_time}', '123,456')
    else:
        nonce = re.search(r'challenge:([0-9a-f]{32}):', probe).group(1)
        report = f'libtmux-control-challenge:{nonce}:3.8,123,456,$0'
    os.write(2, f'unknown command: {report}\n'.encode())
    sys.exit(1)

(root / 'pid').write_text(str(os.getpid()))
os.write(1, b'%begin 0 1 0\n%end 0 1 0\n%session-changed $0 fixture\n')
number = 2
challenged = False

def block(payload=b'', success=True):
    global number
    os.write(1, f'%begin 0 {number} 1\n'.encode() + payload + f'%{"end" if success else "error"} 0 {number} 1\n'.encode())
    number += 1

for line in sys.stdin:
    challenge = re.search(r'libtmux-control-challenge:([0-9a-f]{32}):', line)
    fence = re.search(r'libtmux-control-fence:([0-9a-f]{32})', line)
    if challenge:
        block()
        started = 457 if scenario == 'wrong-generation' else 456
        os.write(1, f'unknown command: libtmux-control-challenge:{challenge.group(1)}:3.8,123,{started},$0\n'.encode())
        challenged = True
    elif fence:
        block()
        os.write(1, f'unknown command: libtmux-control-fence:{fence.group(1)}\n'.encode())
        if challenged and scenario in ('buffered-exit', 'buffered-eof'):
            while not (root / 'release').exists():
                time.sleep(0.002)
            named = b'before-abnormal-eof:' if scenario == 'buffered-eof' else b''
            ending = b'%exit done\n' if scenario == 'buffered-exit' else b''
            os.write(1, b'%output %3 ' + named + b'x' * 32768 + b'\n' + ending)
            sys.exit(0)
        if challenged and scenario == 'stall-writes':
            sys.stdin.read(1)
            (root / 'started').touch()
            time.sleep(30)
    elif scenario == 'flood':
        os.write(1, f'%begin 0 {number} 1\n'.encode())
        (root / 'started').touch()
        while not (root / 'release').exists():
            time.sleep(0.002)
        os.write(1, b'x' * 2048)
        time.sleep(30)
    elif scenario == 'park' and 'park' in line:
        (root / 'started').touch()
        while not (root / 'release').exists():
            time.sleep(0.002)
        block(b'OK\n')
    else:
        (root / 'submitted').touch()
        if 'must-not-run' in line:
            (root / 'unexpected').touch()
        block(b'OK\n')
"#;

#[test]
fn waiting_for_control_capacity_resumes_after_the_active_reply() {
    let fixture = ProtocolFixture::new("park");
    let mode = fixture.attach(ControlLimits {
        max_pending_requests: 1,
        ..ControlLimits::default()
    });
    let first = mode.sender.clone();
    let active = std::thread::spawn(move || {
        first.send(Command::new("display-message").arg("-p").arg("park"))
    });
    fixture.wait_for("started");
    let second = mode.sender.clone();
    let queued = std::thread::spawn(move || {
        second.send(Command::new("display-message").arg("-p").arg("later"))
    });
    std::thread::sleep(Duration::from_millis(30));
    let returned_early = queued.is_finished();
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    active.join().unwrap().unwrap();
    queued.join().unwrap().unwrap();
    assert!(!returned_early);
    mode.shutdown().unwrap();
}

#[test]
fn pause_and_continue_use_the_senders_reply_timeout() {
    let fixture = ProtocolFixture::new("ordinary");
    let mode = fixture
        .attach(ControlLimits::default())
        .reply_timeout(Duration::ZERO);
    for result in [
        mode.sender.pause_pane("%0".parse().unwrap()),
        mode.sender.continue_pane("%0".parse().unwrap()),
    ] {
        let error = result.unwrap_err();
        assert_eq!(error.effect(), Effect::NotSubmitted);
        assert!(matches!(
            std::error::Error::source(&error)
                .and_then(|source| source.downcast_ref::<libtmux_core::Error>()),
            Some(libtmux_core::Error::BeforeSpawn)
        ));
    }
    mode.shutdown().unwrap();
}

#[test]
fn source_shutdown_cancels_only_its_request_on_a_borrowed_connection() {
    let fixture = ProtocolFixture::new("park");
    let (sender, events) = fixture.attach(ControlLimits::default()).split();
    let source = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .default_timeout(Duration::MAX)
        .build()
        .unwrap();
    let routed = source.over_control_mode(&sender).unwrap();
    let (result, completed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        result
            .send(routed.cmd(Command::new("display-message").arg("-p").arg("park")))
            .unwrap();
    });
    fixture.wait_for("started");
    source.shutdown().unwrap();
    let cancelled = completed.recv_timeout(Duration::from_millis(300));
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    worker.join().unwrap();
    let error = cancelled
        .expect("shutdown should wake a routed caller")
        .unwrap_err();
    assert_eq!(terminal_fault(&error), Some(ControlFault::Cancelled));
    let reply = sender
        .send(Command::new("display-message").arg("-p").arg("later"))
        .unwrap();
    assert!(reply.succeeded());
    events.shutdown().unwrap();
}
