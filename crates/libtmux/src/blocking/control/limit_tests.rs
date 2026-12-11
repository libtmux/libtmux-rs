use std::sync::Arc;

use super::tests::managed;
use super::{ControlFault, ControlLimits, ControlMode, ControlNotice, ControlSender, Event};
use crate::blocking::{Command, ObjectError, OutputLimits, Server};

fn display(bytes: usize) -> Command {
    Command::new("display-message")
        .arg("-p")
        .arg("x".repeat(bytes))
}

fn limited_route(server: &Server, sender: &ControlSender, limits: OutputLimits) -> Server {
    let routed = server.over_control_mode(sender).unwrap();
    // Qualification needs probe bytes before testing empty payload budgets.
    let mut core = (*routed.core).clone();
    core.config.output_limits = limits;
    Server::from_core(Arc::new(core))
}

fn fault(error: &ObjectError) -> Option<ControlFault> {
    match error {
        ObjectError::ControlProtocol { fault } => Some(*fault),
        ObjectError::OperationFailure { source, .. }
        | ObjectError::OperationCleanupPending { source } => fault(source),
        ObjectError::OperationAndCleanup { primary, .. } => fault(primary),
        _ => None,
    }
}

#[test]
fn routed_stdout_counts_payload_newlines_without_consuming_wire_budget() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    let (sender, events) = mode.split();
    let source = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .output_limits(OutputLimits::default().max_stdout_bytes(1024))
        .build()
        .unwrap();
    let ordinary = source.cmd(display(1023)).unwrap();
    assert_eq!(ordinary.stdout().len(), 1024);
    let routed = source.over_control_mode(&sender).unwrap();
    let exact = routed.cmd(display(1023)).expect("1024 payload bytes fit");
    assert_eq!(exact.stdout(), ordinary.stdout());
    let error = routed.cmd(display(1024)).unwrap_err();
    assert!(
        matches!(
            error.operation_error(),
            Some(libtmux_core::Error::OutputLimit {
                stream: "stdout",
                limit: 1024
            })
        ),
        "{error:?}"
    );
    let chain = libtmux_core::CommandChain::new(display(511)).then(display(511));
    assert_eq!(routed.chain(chain).unwrap().stdout().len(), 1024);
    let chain = libtmux_core::CommandChain::new(display(512)).then(display(511));
    let error = routed.chain(chain).unwrap_err();
    assert!(
        matches!(
            error.operation_error(),
            Some(libtmux_core::Error::OutputLimit {
                stream: "stdout",
                limit: 1024
            })
        ),
        "{error:?}"
    );
    assert_eq!(
        sender.send(display(1)).unwrap().blocks()[0].output(),
        b"x\n"
    );
    assert_eq!(routed.cmd(display(1)).unwrap().stdout(), b"x\n");
    source.shutdown().unwrap();
    assert!(sender.send(display(1)).unwrap().succeeded());
    events.shutdown().unwrap();
}

#[test]
fn routed_stderr_and_empty_payloads_have_independent_limits() {
    let Some((fixture, mode)) = managed() else {
        return;
    };
    let (sender, events) = mode.split();
    let missing = || Command::new("has-session").arg("-t").arg("no-such-session");
    let expected = sender.send(missing()).unwrap();
    assert!(!expected.succeeded());
    let diagnostic = expected.blocks()[0].output();
    assert!(!diagnostic.is_empty());
    let limits = OutputLimits::default()
        .max_stdout_bytes(0)
        .max_stderr_bytes(diagnostic.len());
    let routed = limited_route(&fixture.server, &sender, limits);
    let exact = routed
        .cmd(missing())
        .expect("stderr uses its own payload cap");
    assert!(!exact.success());
    assert!(exact.stdout().is_empty());
    assert_eq!(exact.stderr(), diagnostic);
    let overflow = limited_route(
        &fixture.server,
        &sender,
        limits.max_stderr_bytes(diagnostic.len() - 1),
    );
    let error = overflow.cmd(missing()).unwrap_err();
    assert!(
        matches!(
            error.operation_error(),
            Some(libtmux_core::Error::OutputLimit { stream: "stderr", limit }) if *limit == diagnostic.len() - 1
        ),
        "{error:?}"
    );
    let empty = limited_route(&fixture.server, &sender, limits.max_stderr_bytes(0));
    assert!(
        empty
            .cmd(Command::new("has-session").arg("-t").arg("fixture"))
            .unwrap()
            .success()
    );
    let error = empty.cmd(display(0)).unwrap_err();
    assert!(
        matches!(
            error.operation_error(),
            Some(libtmux_core::Error::OutputLimit {
                stream: "stdout",
                limit: 0
            })
        ),
        "{error:?}"
    );
    assert!(sender.send(display(1)).unwrap().succeeded());
    events.shutdown().unwrap();
}

#[test]
fn ordered_helpers_use_the_connection_reply_ceiling() {
    let Some((fixture, initial)) = managed() else {
        return;
    };
    initial.shutdown().unwrap();
    let owner = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .output_limits(OutputLimits::default().max_stdout_bytes(64))
        .build()
        .unwrap();
    let mode = ControlMode::attach_raw(&owner, &"$0".parse().unwrap()).unwrap();
    let peer = mode.sender.clone();
    let pane = "%0".parse::<libtmux_core::PaneId>().unwrap();
    assert!(mode.sender.continue_pane(pane.clone()).unwrap().succeeded());
    assert!(mode.sender.pause_pane(pane.clone()).unwrap().succeeded());
    assert_eq!(peer.send(display(1)).unwrap().blocks()[0].output(), b"x\n");
    assert!(mode.sender.continue_pane(pane.clone()).unwrap().succeeded());
    assert_eq!(peer.send(display(1)).unwrap().blocks()[0].output(), b"x\n");
    let flow: Vec<_> = std::iter::from_fn(|| peer.shared.lock().tracker.next_notice())
        .filter_map(|notice| match notice {
            ControlNotice::Event(event @ (Event::Paused { .. } | Event::Continued { .. })) => {
                Some(event)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        flow,
        [
            Event::Continued { pane: pane.clone() },
            Event::Paused { pane: pane.clone() },
            Event::Continued { pane: pane.clone() },
        ]
    );
    fixture.checked([
        "set-hook",
        "-g",
        "after-refresh-client",
        &format!("display-message -p {}", "x".repeat(1023)),
    ]);
    mode.sender
        .mute_pane(&pane)
        .expect("hook output fits the connection limit");
    mode.sender.unmute_pane(&pane).unwrap();
    assert!(mode.sender.send(display(1)).unwrap().succeeded());
    mode.shutdown().unwrap();
}

#[test]
fn genuine_protocol_overflow_still_closes_routed_and_ordered_connections() {
    enum Operation {
        Routed,
        Mute,
        Pause,
        Continue,
    }
    for operation in [
        Operation::Routed,
        Operation::Mute,
        Operation::Pause,
        Operation::Continue,
    ] {
        let Some((fixture, initial)) = managed() else {
            return;
        };
        initial.shutdown().unwrap();
        let mode = ControlMode::attach_raw_with_limits(
            &fixture.server,
            &"$0".parse().unwrap(),
            ControlLimits {
                max_reply_bytes: 512,
                ..ControlLimits::default()
            },
        )
        .unwrap();
        fixture.checked([
            "set-hook",
            "-g",
            "after-refresh-client",
            &format!("display-message -p {}", "x".repeat(1023)),
        ]);
        let pane = "%0".parse().unwrap();
        let error = match operation {
            Operation::Routed => fixture
                .server
                .over_control_mode(&mode.sender)
                .unwrap()
                .cmd(display(1023))
                .unwrap_err(),
            Operation::Mute => mode.sender.mute_pane(&pane).unwrap_err(),
            Operation::Pause => mode.sender.pause_pane(pane).unwrap_err().into(),
            Operation::Continue => mode.sender.continue_pane(pane).unwrap_err().into(),
        };
        assert_eq!(fault(&error), Some(ControlFault::ReplyLimit { limit: 512 }));
        assert!(mode.sender.send(display(1)).is_err());
        assert_eq!(
            fault(&mode.shutdown().unwrap_err()),
            Some(ControlFault::ReplyLimit { limit: 512 })
        );
    }
}
