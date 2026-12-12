use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::tests::{ProtocolFixture, managed};
use super::{
    ControlError, ControlFault, ControlLimits, ControlMode, PaneOutput, PaneRead, Subscription,
};
use crate::blocking::{Command, ObjectError, Server};

#[test]
fn native_pane_iterator_drains_bytes_before_one_terminal_error() {
    let fixture = ProtocolFixture::new("buffered-eof");
    let (sender, events) = fixture.attach(ControlLimits::default()).split();
    let shared = std::sync::Arc::clone(&events.shared);
    let mut output = PaneOutput::new("%3".parse().unwrap(), events, sender);
    std::fs::write(fixture.root.path().join("release"), b"go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while shared.lock().cleanup.is_none() {
        assert!(
            Instant::now() < deadline,
            "producer finishes before iteration"
        );
        std::thread::sleep(super::INTERVAL);
    }
    let mut bytes = Vec::new();
    loop {
        match output.next() {
            Some(Ok(chunk)) => bytes.extend(chunk),
            Some(Err(_)) => break,
            None => panic!("a pane output iterator must identify terminal EOF"),
        }
    }
    let expected = [b"before-abnormal-eof:".as_slice(), &vec![b'x'; 32 * 1024]].concat();
    assert_eq!(bytes, expected);
    assert!(output.next().is_none());
    assert!(output.next_chunk().is_none());
    let shutdown = fixture.server.shutdown().unwrap_err();
    assert!(
        matches!(shutdown, ObjectError::OperationFailure { source, .. }
        if matches!(*source, ObjectError::ControlProtocol { fault: ControlFault::Disconnected }))
    );
    assert!(
        fixture.server.shutdown().is_err(),
        "terminal evidence is retained for repeated shutdown"
    );
}

#[test]
fn awaited_control_cleanup_keeps_primary_pending_and_failure_evidence() {
    let failure = ControlError::protocol(ControlFault::Deadline, true)
        .cleanup(libtmux_core::supervision::CleanupErrors {
            kill: Some(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            reap: None,
        })
        .pending();
    let retained = failure.clone();
    let mapped = failure.after(ObjectError::CoreOperation {
        source: std::sync::Arc::new(libtmux_core::Error::FramedRead),
    });
    let ObjectError::OperationCleanupPending { source } = mapped else {
        panic!("pending evidence retained");
    };
    let ObjectError::OperationAndCleanup { primary, cleanup } = *source else {
        panic!("independent cleanup evidence retained");
    };
    assert!(
        matches!(*primary, ObjectError::CoreOperation { source } if matches!(*source, libtmux_core::Error::FramedRead))
    );
    assert!(matches!(
        *cleanup,
        ObjectError::OperationCleanupPending { .. }
    ));
    assert_eq!(
        retained
            .cleanup_errors()
            .unwrap()
            .kill
            .as_ref()
            .unwrap()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

#[test]
fn routed_shutdown_seals_source_and_keeps_borrowed_connection_usable() {
    let Some((fixture, initial)) = managed() else {
        return;
    };
    initial.shutdown().unwrap();
    let connection_owner = Server::at(fixture.server.socket_path())
        .unwrap()
        .with_executable(fixture.server.tmux_executable());
    let (sender, events) = ControlMode::attach(&connection_owner, &"$0".parse().unwrap())
        .unwrap()
        .split();
    let routed = fixture.server.over_control_mode(&sender).unwrap();
    let sibling = fixture.server.over_control_mode(&sender).unwrap();
    let first = routed
        .cmd(Command::new("display-message").arg("-p").arg("routed"))
        .unwrap();
    let second = sibling
        .cmd(Command::new("display-message").arg("-p").arg("sibling"))
        .unwrap();
    assert_eq!(first.stdout(), b"routed\n");
    assert_ne!(first.request_id(), second.request_id());
    let derived_client = ControlMode::attach(&routed, &"$0".parse().unwrap()).unwrap();
    assert!(
        routed
            .clients()
            .unwrap()
            .iter()
            .any(crate::blocking::Client::is_own)
    );
    routed.shutdown().unwrap();
    assert!(routed.core.control_pids.lock().unwrap().is_empty());
    for server in [&routed, &sibling, &fixture.server] {
        assert!(
            server
                .cmd(Command::new("display-message").arg("-p").arg("closed"))
                .is_err()
        );
        assert!(server.cmd(Command::new("-V")).is_err());
        assert!(server.over_control_mode(&sender).is_err());
        assert!(ControlMode::attach(server, &"$0".parse().unwrap()).is_err());
    }
    assert!(
        derived_client
            .send(
                Command::new("display-message")
                    .arg("-p")
                    .arg("closed owned")
            )
            .is_err()
    );
    assert!(
        sender
            .send(
                Command::new("display-message")
                    .arg("-p")
                    .arg("borrowed alive")
            )
            .unwrap()
            .succeeded()
    );
    routed.shutdown().unwrap();
    sibling.shutdown().unwrap();
    connection_owner.shutdown().unwrap();
    assert!(sender.is_closed());
    drop(events);
}

#[test]
fn native_control_vocabulary_streams_and_captures_exact_pane_output() {
    let Some((fixture, initial)) = managed() else {
        return;
    };
    initial.shutdown().unwrap();
    let gate = fixture
        .server
        .socket_path()
        .parent()
        .unwrap()
        .join("stream-release");
    let script = format!(
        "while [ ! -f '{}' ]; do sleep 0.01; done; printf 'native-stream-marker'; exec sleep 30",
        gate.display()
    );
    let receipt = fixture
        .server
        .new_session(libtmux_core::NewSession::new("native-stream").command(script))
        .unwrap();
    let pane = fixture
        .server
        .pane_by_id(&receipt.pane().id())
        .unwrap()
        .unwrap();
    let mut output = pane.stream_output().unwrap();
    output
        .sender()
        .subscribe(
            "pane-name",
            &Subscription::Pane(pane.id().clone()),
            "#{pane_id}",
        )
        .unwrap();
    output.sender().unsubscribe("pane-name").unwrap();
    output.sender().pause_after(Duration::from_secs(1)).unwrap();
    let within = Duration::from_millis(20);
    let stopper = output.sender().clone();
    let (idle, waiting) = mpsc::sync_channel(1);
    let (tx, rx) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let start = Instant::now();
        idle.send((output.next_chunk_timeout(within), start.elapsed()))
            .unwrap();
        let mut bytes = Vec::new();
        while bytes.len() < b"native-stream-marker".len() {
            let PaneRead::Chunk(chunk) = output.next_chunk_timeout(Duration::MAX).unwrap() else {
                panic!("the same stream resumes after a timeout");
            };
            bytes.extend(chunk);
        }
        let snapshot = output.snapshot(|chunk| bytes.extend_from_slice(chunk));
        let result = output.shutdown();
        tx.send((bytes, snapshot, result)).unwrap();
    });
    let quiet = waiting.recv_timeout(Duration::from_secs(3));
    std::fs::write(gate, b"go").unwrap();
    let observed = rx.recv_timeout(Duration::from_secs(4));
    if observed.is_err() {
        let _ = stopper.shutdown();
    }
    worker.join().unwrap();
    let (idle, elapsed) = quiet.expect("an idle read returns without help from the writer");
    assert_eq!(idle.unwrap(), PaneRead::TimedOut);
    assert!(elapsed >= within);
    let (bytes, snapshot, shutdown) = observed.expect("bounded output and capture");
    assert_eq!(bytes, b"native-stream-marker");
    assert!(snapshot.unwrap().iter().any(|line| {
        line.as_bytes()
            .windows(b"native-stream-marker".len())
            .any(|window| window == b"native-stream-marker")
    }));
    shutdown.unwrap();
    fixture.server.shutdown().unwrap();
}

#[test]
fn control_failure_classification_survives_a_second_owner() {
    for error in [
        ControlError::from(libtmux_core::control::ControlCommandRefusal::BlockingCommand),
        ControlError::from(libtmux_core::Error::BeforeSpawn),
        ControlError::from(libtmux_core::Error::SessionNameInUse),
    ] {
        let shared: ObjectError = error.clone().into();
        let expected = (shared.kind(), shared.operation_effect(), shared.to_string());
        drop(shared);
        let last: ObjectError = error.into();
        assert_eq!(
            expected,
            (last.kind(), last.operation_effect(), last.to_string())
        );
    }
}

#[test]
fn sender_rejects_native_release_defects_before_admission() {
    let Some((_fixture, mode)) = managed() else {
        return;
    };
    let (sender, events) = mode.split();
    if sender.version().to_string() != "3.7" {
        return;
    }
    for command in [
        Command::new("break-pane").arg("-d"),
        Command::new("rename-window").arg("bad:name"),
    ] {
        let error = sender.send(command).unwrap_err();
        assert!(
            matches!(error, ObjectError::CapabilityDefective { .. }),
            "{error:?}"
        );
    }
    events.shutdown().unwrap();
}
