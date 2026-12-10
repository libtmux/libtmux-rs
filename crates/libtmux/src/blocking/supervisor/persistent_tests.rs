use std::time::{Duration, Instant};

use libtmux_core::{Effect, Error};

use crate::blocking::control::{ControlLimits, ControlMode};
use crate::blocking::test::TestServer;
use crate::blocking::{ControlClientLimits, RequestOptions, RequestTimeout, SessionId};

#[allow(
    clippy::unwrap_used,
    reason = "fixture setup failures must fail these control contract tests"
)]
fn fixture(limits: ControlClientLimits) -> Option<(TestServer, SessionId)> {
    let guard = TestServer::builder()
        .control_client_limits(limits)
        .start()
        .unwrap();
    if !guard
        .server()
        .daemon_version()
        .unwrap()
        .managed_control_eligible(true)
    {
        guard.shutdown().unwrap();
        return None;
    }
    let session = guard.session("persistent-limits").unwrap();
    let id = session.id().clone();
    Some((guard, id))
}

#[test]
fn configured_persistent_client_limit_waits_for_its_timeout_and_reuses_reaped_capacity() {
    let Some((guard, session)) = fixture(
        ControlClientLimits::default()
            .max_clients(1)
            .acquire_timeout(Some(Duration::from_millis(50))),
    ) else {
        return;
    };
    let first = ControlMode::attach_raw(guard.server(), &session).unwrap();
    let started = Instant::now();
    let attempted = ControlMode::attach_raw(&guard.server().clone(), &session);
    let elapsed = started.elapsed();
    let refusal = match attempted {
        Ok(mode) => {
            mode.shutdown().unwrap();
            None
        }
        Err(error) => Some(error),
    };
    first.shutdown().unwrap();
    let next = ControlMode::attach_raw(guard.server(), &session)
        .expect("a reaped client releases its configured slot");
    next.shutdown().unwrap();
    guard.shutdown().unwrap();
    let error = refusal.expect("the configured persistent lane was saturated");
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(matches!(
        std::error::Error::source(&error).and_then(|source| source.downcast_ref::<Error>()),
        Some(Error::Busy { limit: 1 })
    ));
    assert!(elapsed >= Duration::from_millis(40));
    assert!(elapsed < Duration::from_secs(2));
}

#[test]
fn control_events_shutdown_waits_for_owned_resources() {
    let Some((guard, session)) = fixture(
        ControlClientLimits::default()
            .max_clients(1)
            .acquire_timeout(Some(Duration::ZERO)),
    ) else {
        return;
    };
    let server = guard.server();
    let (sender, events) = ControlMode::attach_raw(server, &session).unwrap().split();

    // Hold the registration lock so the owner cannot finish releasing the PID.
    let pids = server.core.control_pids.lock().unwrap();
    let pid = *pids.iter().next().unwrap();
    let started = Instant::now();
    let shutdown = events.shutdown();
    let elapsed = started.elapsed();
    drop(pids);

    assert!(
        matches!(
            shutdown,
            Err(crate::blocking::Error::OperationCleanupPending { .. })
        ),
        "shutdown while the PID is still registered: {shutdown:?}"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown took {elapsed:?}"
    );

    sender.shutdown().unwrap();
    assert!(!server.owns_control_client(pid));
    ControlMode::attach_raw(server, &session)
        .expect("confirmed shutdown releases its persistent slot")
        .shutdown()
        .unwrap();
    guard.shutdown().unwrap();
}

#[test]
fn configured_persistent_admission_honours_cancellation_then_waits_for_reaping() {
    let Some((guard, session)) = fixture(ControlClientLimits::default().max_clients(1)) else {
        return;
    };
    let first = ControlMode::attach_raw(guard.server(), &session).unwrap();
    let request = RequestOptions {
        timeout: RequestTimeout::After(Duration::from_secs(2)),
        ..RequestOptions::default()
    };
    let cancellation = request.cancellation.clone();
    let server = guard.server().clone();
    let target = session.clone();
    let waiting = std::thread::spawn(move || {
        ControlMode::attach_with_options(&server, &target, ControlLimits::default(), request)
    });
    std::thread::sleep(Duration::from_millis(30));
    cancellation.cancel();
    let refusal = match waiting.join().unwrap() {
        Ok(mode) => {
            mode.shutdown().unwrap();
            None
        }
        Err(error) => Some(error),
    };
    let server = guard.server().clone();
    let target = session.clone();
    let waiting = std::thread::spawn(move || {
        ControlMode::attach_with_options(
            &server,
            &target,
            ControlLimits::default(),
            RequestOptions {
                timeout: RequestTimeout::After(Duration::from_secs(2)),
                ..RequestOptions::default()
            },
        )
    });
    std::thread::sleep(Duration::from_millis(30));
    let waited_for_first = !waiting.is_finished();
    first.shutdown().unwrap();
    let next = waiting
        .join()
        .unwrap()
        .expect("a waiting client enters after the previous client is reaped");
    next.shutdown().unwrap();
    guard.shutdown().unwrap();
    let error = refusal.expect("cancellation refuses the waiting attachment");
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(matches!(
        std::error::Error::source(&error).and_then(|source| source.downcast_ref::<Error>()),
        Some(Error::CancelledBeforeSpawn)
    ));
    assert!(waited_for_first);
}

#[test]
fn typed_control_preserves_blocks_hook_failures_redaction_and_owned_pids() {
    use crate::blocking::{Command, Error as ClientError, TmuxText};
    use libtmux_core::control::BlockResult;

    let Some((guard, session)) = fixture(ControlClientLimits::default()) else {
        return;
    };
    let limits = crate::blocking::ControlLimits::default()
        .max_line_bytes(4096)
        .max_block_bytes(4096)
        .max_reply_blocks(8)
        .max_pending_requests(2)
        .max_events(4)
        .max_event_bytes(1024)
        .drain_timeout(Duration::from_millis(50));
    let attached: Result<ControlMode, ClientError> =
        ControlMode::attach_with_limits(guard.server(), &session, limits);
    let mode = attached.unwrap();
    let pid = guard
        .server()
        .clients()
        .unwrap()
        .into_iter()
        .find(crate::blocking::Client::is_own)
        .unwrap()
        .pid();
    assert!(guard.server().owns_control_client(pid));
    let answer: Result<BlockResult, ClientError> =
        mode.send(Command::new("display-message").arg("-p").arg("typed"));
    let answer = answer.unwrap();
    assert!(answer.succeeded());
    assert!(answer.number() > 0);
    assert_eq!(answer.output(), &[TmuxText::from("typed")]);
    assert_eq!(answer.blocks()[0].output(), b"typed\n");
    let raw: libtmux_core::control::ControlReply = mode
        .send_raw(Command::new("display-message").arg("-p").arg("raw"))
        .unwrap();
    assert_eq!(raw.blocks()[0].output(), b"raw\n");
    let (sender, events) = mode.split();
    let secret = sender
        .send(
            Command::new("set-option")
                .arg("-g")
                .arg("status")
                .sensitive_arg("private-value"),
        )
        .unwrap();
    assert!(!secret.succeeded());
    let refusal = secret.refusal_for("set-option").unwrap();
    assert!(!format!("{refusal:?}").contains("private-value"));
    assert!(!format!("{refusal}").contains("private-value"));
    assert!(
        guard
            .server()
            .cmd(Command::new("split-window").arg("-d").arg("-t").arg("%0"))
            .unwrap()
            .success()
    );
    assert!(
        guard
            .server()
            .cmd(Command::new("select-pane").arg("-t").arg("%1"))
            .unwrap()
            .success()
    );
    assert!(
        guard
            .server()
            .cmd(
                Command::new("set-hook")
                    .arg("-g")
                    .arg("after-select-pane")
                    .arg("select-pane -t %4294967295")
            )
            .unwrap()
            .success()
    );
    let hooked = sender
        .send(Command::new("select-pane").arg("-t").arg("%0"))
        .unwrap();
    assert!(!hooked.succeeded(), "{hooked:?}");
    assert_eq!(hooked.hook_failures(), 1);
    assert_eq!(hooked.blocks().len(), 1);
    assert!(hooked.blocks()[0].succeeded());
    events.shutdown().unwrap();
    assert!(!guard.server().owns_control_client(pid));
    guard.shutdown().unwrap();
}

#[test]
fn typed_control_limits_refuse_invalid_counts_and_small_reply_drains() {
    use crate::blocking::Error as ClientError;

    let Some((guard, session)) = fixture(
        ControlClientLimits::default()
            .max_clients(1)
            .acquire_timeout(Some(Duration::from_millis(100))),
    ) else {
        return;
    };
    for pending in [0, usize::MAX] {
        let result: Result<ControlMode, ClientError> = ControlMode::attach_with_limits(
            guard.server(),
            &session,
            crate::blocking::ControlLimits::default().max_pending_requests(pending),
        );
        let error = result.unwrap_err();
        assert_eq!(error.operation_effect(), Some(Effect::NotSubmitted));
        assert_eq!(error.kind(), crate::blocking::ErrorKind::Refused);
    }
    let error = ControlMode::attach_with_limits(
        guard.server(),
        &session,
        crate::blocking::ControlLimits::default().max_block_bytes(1),
    )
    .unwrap_err();
    assert_eq!(
        control_fault(&error),
        Some(crate::blocking::control::ControlFault::ReplyLimit { limit: 1 }),
        "{error:?}"
    );
    let mode = ControlMode::attach(guard.server(), &session)
        .expect("failed attachment releases its persistent slot after reaping");
    mode.shutdown().unwrap();
    let socket = guard.server().socket_path().to_owned();
    let _reported_terminal_failure = guard.shutdown();
    assert!(!socket.exists());
}

fn control_fault(error: &crate::blocking::Error) -> Option<crate::blocking::control::ControlFault> {
    match error {
        crate::blocking::Error::ControlProtocol { fault } => Some(*fault),
        crate::blocking::Error::OperationFailure { source, .. }
        | crate::blocking::Error::OperationCleanupPending { source }
        | crate::blocking::Error::OperationAndCleanup {
            primary: source, ..
        } => control_fault(source),
        _ => None,
    }
}
