use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use libtmux_core::{Effect, Error};

use super::Children;
use crate::blocking::{ActiveRequest, CancellationToken, Server};

#[path = "../../../tests/blocking_common/supervision.rs"]
mod fixture;

fn options(duration: Duration, limit: usize) -> ActiveRequest {
    ActiveRequest {
        budget: fixture::budget(duration, limit),
        output_limits: crate::blocking::OutputLimits::default()
            .max_stdout_bytes(limit)
            .max_stderr_bytes(limit),
        unbounded: false,
        cancellation: CancellationToken::default(),
        owner_cancellation: CancellationToken::default(),
    }
}

#[test]
fn one_shot_control_stdin_stays_open_without_supplying_bytes() {
    let fixture = fixture::Fixture::new();
    let executable = fixture.path("stdin-state");
    // Keep a writer on the original inode, as a concurrent fork could.
    #[cfg(target_os = "linux")]
    let _writer = std::fs::File::create(&executable).unwrap();
    crate::blocking::executable_fixture::install(
        &executable,
        br#"#!/bin/sh
exec python3 -c '
import os

os.set_blocking(0, False)
try:
    data = os.read(0, 1)
except BlockingIOError:
    print("stdin=held")
else:
    print("stdin=eof" if not data else "stdin=bytes")
' "$@"
"#,
        Duration::from_secs(5),
    )
    .expect("stdin probe is executable");
    let server = Server::at(fixture.path("socket"))
        .unwrap()
        .with_executable(executable);
    let cases: &[(&[&str], &[u8])] = &[
        (&["-N", "-C", "capture-pane"], b"stdin=held\n"),
        (&["-C", "-N", "capture-pane"], b"stdin=held\n"),
        (&["capture-pane"], b"stdin=eof\n"),
        (&["capture-pane", "-C"], b"stdin=eof\n"),
        (&["run-shell", "-C", "literal"], b"stdin=eof\n"),
        (&["-N", "run-shell", "-C", "literal"], b"stdin=eof\n"),
    ];
    for &(arguments, expected) in cases {
        let (output, late) = server
            .core
            .output(arguments, options(Duration::from_secs(3), 1024), None)
            .unwrap();
        assert!(output.status.success(), "{arguments:?}");
        assert!(!late, "{arguments:?}");
        assert_eq!(output.stdout, expected, "{arguments:?}");
        assert!(output.stderr.is_empty(), "{arguments:?}");
    }
    server.shutdown().unwrap();
}

#[test]
fn builder_output_limits_apply_to_their_own_streams() {
    let fixture = fixture::Fixture::new();
    for (limited, stdout, stderr) in [("stdout", 4, 32), ("stderr", 32, 4)] {
        let server = Server::builder()
            .socket_path(fixture.path("socket"))
            .output_limits(
                crate::blocking::OutputLimits::default()
                    .max_stdout_bytes(stdout)
                    .max_stderr_bytes(stderr),
            )
            .build()
            .expect("native builder");
        let source = if limited == "stdout" {
            "import os; os.write(1, b'abc'); os.write(2, b'stderr has room')"
        } else {
            "import os; os.write(1, b'stdout has room'); os.write(2, b'abc')"
        };
        server
            .core
            .children
            .dispatch(
                fixture.child(source),
                server
                    .core
                    .request(server.core.operation_deadline())
                    .unwrap(),
                None,
            )
            .expect("independent stream budgets allow the other stream");
        let source = if limited == "stdout" {
            "import os; os.write(1, b'abcde')"
        } else {
            "import os; os.write(2, b'abcde')"
        };
        let error = server
            .core
            .children
            .dispatch(
                fixture.child(source),
                server
                    .core
                    .request(server.core.operation_deadline())
                    .unwrap(),
                None,
            )
            .expect_err("configured stream cap");
        assert!(
            matches!(error, Error::OutputLimit { stream, limit: 4 } if stream == limited),
            "{error}"
        );
    }
}

#[test]
fn default_public_requests_use_the_builders_output_limits() {
    let fixture = fixture::Fixture::new();
    let executable = fixture.path("tmux-budget");
    // Keep a writer on the original inode, as a concurrent fork could.
    #[cfg(target_os = "linux")]
    let _writer = std::fs::File::create(&executable).unwrap();
    crate::blocking::executable_fixture::install(
        &executable,
        b"#!/bin/sh\nprintf abcde >&2\nexit 1\n",
        Duration::from_secs(5),
    )
    .expect("the limited client is executable");
    let server = Server::builder()
        .socket_path(fixture.path("socket"))
        .tmux_executable(executable)
        .output_limits(crate::blocking::OutputLimits::default().max_stderr_bytes(4))
        .build()
        .unwrap();
    let receipt = libtmux_core::NewSession::new("budget")
        .decode(server.socket_path(), b"123 456 %0 $0 @0\n")
        .unwrap();
    let errors = [
        server.new_session("budget").unwrap_err(),
        server.generation().unwrap_err(),
        server
            .snapshots::<libtmux_core::SessionSnapshot>()
            .unwrap_err(),
        server.observe_pane(receipt.pane().id()).unwrap_err(),
        server.capture(receipt.pane()).unwrap_err(),
        server
            .new_window(&receipt.session_key(), "budget")
            .unwrap_err(),
        server
            .split_window(
                &receipt.window_key(),
                libtmux_core::SplitPane::new(libtmux_core::SplitDirection::Below),
            )
            .unwrap_err(),
        server
            .split_pane(
                receipt.pane(),
                libtmux_core::SplitPane::new(libtmux_core::SplitDirection::Below),
            )
            .unwrap_err(),
        server.kill_created_session(&receipt).unwrap_err(),
    ];
    for error in errors {
        let mut cause = error.operation_error().unwrap();
        loop {
            cause = match cause {
                Error::OutputLimit {
                    stream: "stderr",
                    limit: 4,
                } => break,
                Error::AdmissionFailed { source }
                | Error::ObservationFailed { source, .. }
                | Error::CleanupPending(source)
                | Error::Cleanup {
                    primary: source, ..
                } => source,
                _ => panic!("configured cap was ignored: {error}"),
            };
        }
    }
}

#[test]
fn default_public_requests_share_the_builders_deadline() {
    let fixture = fixture::Fixture::new();
    let server = stalled_native_server(&fixture, Duration::from_millis(100));
    let started = Instant::now();
    let error = server.generation().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2), "{error}");
    server
        .close_ordinary()
        .expect("the timed-out client was reaped");
    #[cfg(target_os = "linux")]
    if fixture.path("pid").exists() {
        fixture.assert_reaped("pid");
    }
}

fn stalled_native_server(fixture: &fixture::Fixture, timeout: Duration) -> Server {
    let executable = fixture.path("tmux-stalled");
    crate::blocking::executable_fixture::install(
        &executable,
        b"#!/bin/sh\nprintf '%s' \"$$\" > \"${0%/*}/pid\"\nexec sleep 30\n",
        Duration::from_secs(5),
    )
    .expect("stalled tmux fixture is executable");
    Server::builder()
        .socket_path(fixture.path("socket"))
        .tmux_executable(executable)
        .default_timeout(timeout)
        .build()
        .unwrap()
}

#[test]
fn configured_admission_waits_then_reuses_a_reaped_slot() {
    let fixture = fixture::Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.path("socket"))
        .dispatch_limits(crate::blocking::DispatchLimits::default().max_in_flight(1))
        .build()
        .unwrap();
    let children = server.core.children.clone();
    let request = server
        .core
        .request(server.core.operation_deadline())
        .unwrap();
    let command = fixture.child(fixture::PARKED);
    let first = std::thread::spawn(move || children.dispatch(command, request, None));
    fixture.wait_for("pid");
    let children = server.core.children.clone();
    let request = server
        .core
        .request(server.core.operation_deadline())
        .unwrap();
    let command = fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let second = std::thread::spawn(move || children.dispatch(command, request, None));
    std::thread::sleep(Duration::from_millis(30));
    let waited = !second.is_finished();
    let ran_before_release = fixture.path("ran").exists();
    std::fs::write(fixture.path("release"), b"").unwrap();
    assert!(first.join().unwrap().unwrap().0.status.success());
    assert!(second.join().unwrap().unwrap().0.status.success());
    assert!(waited, "the queued request waits for capacity");
    assert!(!ran_before_release);
    assert!(fixture.path("ran").exists());
    #[cfg(target_os = "linux")]
    fixture.assert_reaped("pid");
}

#[test]
fn admission_timeout_deadline_and_cancellation_do_not_submit_work() {
    let fixture = fixture::Fixture::new();
    let children = Children::with_limits(
        crate::blocking::DispatchLimits::default()
            .max_in_flight(1)
            .acquire_timeout(Some(Duration::from_millis(50))),
    );
    let held = children
        .reserve_ordinary(&options(Duration::from_secs(3), 1024))
        .unwrap();
    let command = || fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let started = Instant::now();
    let error = children
        .dispatch(command(), options(Duration::from_secs(2), 1024), None)
        .unwrap_err();
    assert!(matches!(error, Error::Busy { limit: 1 }), "{error}");
    assert!(started.elapsed() >= Duration::from_millis(40));
    assert!(started.elapsed() < Duration::from_secs(1));
    let children = Children {
        acquire_timeout: Some(Duration::from_secs(2)),
        ..children
    };
    let started = Instant::now();
    let error = children
        .dispatch(command(), options(Duration::from_millis(20), 1024), None)
        .unwrap_err();
    assert!(matches!(error, Error::BeforeSpawn), "{error}");
    assert!(started.elapsed() < Duration::from_secs(1));
    let request = options(Duration::from_secs(2), 1024);
    let cancellation = request.cancellation.clone();
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        cancellation.cancel();
    });
    let started = Instant::now();
    let error = children.dispatch(command(), request, None).unwrap_err();
    cancel.join().unwrap();
    assert!(matches!(error, Error::CancelledBeforeSpawn), "{error}");
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!fixture.path("ran").exists());
    drop(held);
}

#[test]
fn an_overflowing_builder_timeout_is_unbounded_and_still_cancellable() {
    let fixture = fixture::Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.path("socket"))
        .default_timeout(Duration::MAX)
        .build()
        .unwrap();
    let request = server
        .core
        .request(server.core.operation_deadline())
        .unwrap();
    assert_eq!(request.deadline(), None);
    let cancellation = request.cancellation.clone();
    let children = server.core.children.clone();
    let command = fixture.child(fixture::PARKED);
    let worker = std::thread::spawn(move || children.dispatch(command, request, None));
    fixture.wait_for("pid");
    cancellation.cancel();
    let error = worker.join().unwrap().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error}");
    #[cfg(target_os = "linux")]
    fixture.assert_reaped("pid");
}

#[test]
fn parked_clients_leave_ordinary_capacity_available_and_share_the_closed_gate() {
    let fixture = fixture::Fixture::new();
    let children = Children::with_limit(1);
    let parked = children.clone();
    let command = fixture.child(fixture::PARKED);
    let first = std::thread::spawn(move || {
        parked.dispatch_parked(command, options(Duration::from_secs(3), 1024), Arc::new(()))
    });
    fixture.wait_for("pid");
    let command = || fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let ordinary = children.dispatch(command(), options(Duration::from_secs(2), 1024), None);
    std::fs::write(fixture.path("release"), b"").unwrap();
    first.join().unwrap().unwrap();
    ordinary.expect("a parked client does not consume ordinary capacity");
    assert!(fixture.path("ran").exists());
    children.close_ordinary().unwrap();
    assert!(matches!(children.ensure_open(), Err(Error::Closed)));
    let error = children
        .dispatch_parked(
            command(),
            options(Duration::from_secs(2), 1024),
            Arc::new(()),
        )
        .unwrap_err();
    assert!(matches!(error, Error::Closed), "{error}");
}

#[test]
fn parked_reservations_outlive_a_caller_until_owned_cleanup_finishes() {
    let fixture = fixture::Fixture::new();
    let gate = Arc::new(CleanupGate::default());
    let release = ReleaseCleanup(gate.clone());
    let children = Children {
        cleanup_gate: Some(gate.clone()),
        ..Children::with_limit(1)
    };
    let reservation = Arc::new(());
    let retained = Arc::downgrade(&reservation);
    let request = options(Duration::from_secs(3), 1024);
    let cancellation = request.cancellation.clone();
    let worker = children.clone();
    let command = fixture.child(fixture::PARKED);
    let caller = std::thread::spawn(move || worker.dispatch_parked(command, request, reservation));
    fixture.wait_for("pid");
    cancellation.cancel();
    gate.wait_for_owner();
    let result = caller.join().unwrap();
    let held_during_cleanup = retained.upgrade().is_some();
    drop(release);
    children
        .close_ordinary()
        .expect("parked child cleanup finishes");
    let end = Instant::now() + Duration::from_secs(1);
    while retained.upgrade().is_some() && Instant::now() < end {
        std::thread::yield_now();
    }
    assert!(
        matches!(result, Err(Error::CleanupPending(_))),
        "{result:?}"
    );
    assert!(
        held_during_cleanup,
        "caller loss cannot return a parked slot early"
    );
    assert!(retained.upgrade().is_none());
    #[cfg(target_os = "linux")]
    fixture.assert_reaped("pid");
}

#[test]
fn shutdown_cancels_unbounded_ordinary_and_parked_children_without_cancelling_callers() {
    let ordinary = fixture::Fixture::new();
    let parked = fixture::Fixture::new();
    let server = Server::builder()
        .socket_path(ordinary.path("socket"))
        .default_timeout(Duration::MAX)
        .dispatch_limits(crate::blocking::DispatchLimits::default().max_in_flight(1))
        .build()
        .unwrap();
    let request = server.core.request(None).unwrap();
    let first_cancellation = request.cancellation.clone();
    let children = server.core.children.clone();
    let command = ordinary.child(fixture::PARKED);
    let first = std::thread::spawn(move || children.dispatch(command, request, None));
    ordinary.wait_for("pid");
    let request = server.core.request(None).unwrap();
    let second_cancellation = request.cancellation.clone();
    let children = server.core.children.clone();
    let command = parked.child(fixture::PARKED);
    let second =
        std::thread::spawn(move || children.dispatch_parked(command, request, Arc::new(())));
    parked.wait_for("pid");
    let request = server.core.request(None).unwrap();
    let children = server.core.children.clone();
    let command = ordinary.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let queued = std::thread::spawn(move || children.dispatch(command, request, None));
    let result = server.core.children.shutdown();
    if result.is_err() {
        first_cancellation.cancel();
        second_cancellation.cancel();
    }
    let first = first.join().unwrap();
    let second = second.join().unwrap();
    let queued = queued.join().unwrap();
    result.expect("shutdown cancels and reaps unbounded children");
    assert!(matches!(first, Err(Error::Cancelled)), "{first:?}");
    assert!(matches!(second, Err(Error::Cancelled)), "{second:?}");
    assert!(matches!(queued, Err(Error::Closed)), "{queued:?}");
    assert!(!first_cancellation.is_cancelled());
    assert!(!second_cancellation.is_cancelled());
    assert!(!ordinary.path("ran").exists());
    server
        .core
        .children
        .shutdown()
        .expect("shutdown is repeatable");
    #[cfg(target_os = "linux")]
    {
        ordinary.assert_reaped("pid");
        parked.assert_reaped("pid");
    }
}

#[test]
fn shutdown_interrupts_a_public_unbounded_generation_lookup() {
    let fixture = fixture::Fixture::new();
    let server = stalled_native_server(&fixture, Duration::MAX);
    let worker = server.clone();
    let caller = std::thread::spawn(move || worker.generation());
    fixture.wait_for("pid");
    let shutdown = server.shutdown();
    if shutdown.is_err() {
        server.core.children.ordinary.cancellation.cancel();
    }
    let error = caller.join().unwrap().unwrap_err();
    shutdown.expect("shutdown interrupts the unbounded lookup");
    assert_eq!(error.operation_effect(), Some(Effect::Observation));
    assert!(
        matches!(error.operation_error().unwrap(), Error::ObservationFailed { source, .. } if matches!(source.as_ref(), Error::Cancelled)),
        "{error}"
    );
    #[cfg(target_os = "linux")]
    fixture.assert_reaped("pid");
}

#[test]
fn shutdown_reports_delayed_reaping_and_keeps_the_parked_reservation() {
    let fixture = fixture::Fixture::new();
    let gate = Arc::new(CleanupGate::default());
    let release = ReleaseCleanup(gate.clone());
    let children = Children {
        cleanup_gate: Some(gate.clone()),
        ..Children::with_limit(1)
    };
    let reservation = Arc::new(());
    let retained = Arc::downgrade(&reservation);
    let mut request = options(Duration::from_secs(3), 1024);
    request.unbounded = true;
    let backup = request.cancellation.clone();
    let worker = children.clone();
    let command = fixture.child(fixture::PARKED);
    let caller = std::thread::spawn(move || worker.dispatch_parked(command, request, reservation));
    fixture.wait_for("pid");
    let pending = children.shutdown();
    if pending.is_err() {
        backup.cancel();
    }
    gate.wait_for_owner();
    let held_during_cleanup = retained.upgrade().is_some();
    drop(release);
    let finished = children.shutdown();
    let caller = caller.join().unwrap();
    assert!(
        matches!(pending, Err(Error::CleanupPending(_))),
        "{pending:?}"
    );
    assert!(held_during_cleanup);
    finished.expect("repeated shutdown confirms actual reaping");
    assert!(caller.is_err(), "{caller:?}");
    #[cfg(target_os = "linux")]
    fixture.assert_reaped("pid");
}

#[derive(Debug, Default)]
pub(super) struct CleanupGate {
    entered: AtomicBool,
    released: Mutex<bool>,
    changed: Condvar,
    pub(super) fail: bool,
    panic: bool,
}

impl CleanupGate {
    pub(super) fn wait(&self) {
        self.entered.store(true, Ordering::Release);
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.changed.wait(released).unwrap();
        }
        drop(released);
        assert!(!self.panic, "injected supervisor panic before cleanup");
    }

    fn wait_for_owner(&self) {
        let end = Instant::now() + Duration::from_secs(3);
        while !self.entered.load(Ordering::Acquire) {
            assert!(Instant::now() < end, "owner did not enter cleanup");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

struct ReleaseCleanup(Arc<CleanupGate>);

impl Drop for ReleaseCleanup {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_close_confirms_delayed_cleanup_across_clones() {
    let fixture = fixture::Fixture::new();
    let gate = Arc::new(CleanupGate::default());
    let release = ReleaseCleanup(gate.clone());
    let children = Children {
        cleanup_gate: Some(gate.clone()),
        ..Children::with_limit(1)
    };
    let mut server = Server::at(fixture.path("socket")).unwrap();
    Arc::make_mut(&mut server.core).children = children.clone();
    let clone = server.clone();
    let worker = children.clone();
    let command = fixture.child(fixture::PARKED);
    let request = options(Duration::from_secs(5), 4096);
    let cancellation = request.cancellation.clone();
    let caller = std::thread::spawn(move || worker.dispatch(command, request, None));
    fixture.wait_for("pid");
    cancellation.cancel();
    gate.wait_for_owner();
    let result = caller.join().unwrap();
    assert!(
        matches!(result, Err(Error::CleanupPending(_))),
        "{result:?}"
    );
    let side_effect =
        || fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    assert!(matches!(
        children.dispatch(side_effect(), options(Duration::from_secs(3), 4096), None),
        Err(Error::Busy { limit: 1 })
    ));
    let started = Instant::now();
    let pending = server.close_ordinary();
    assert!(
        matches!(
            pending
                .as_ref()
                .map_err(libtmux_core::driver::Error::operation_error),
            Err(Some(Error::CleanupPending(_)))
        ),
        "{pending:?}"
    );
    assert_eq!(
        pending.unwrap_err().operation_effect(),
        Some(Effect::Unknown)
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    let pid = std::fs::read_to_string(fixture.path("pid")).unwrap();
    assert!(std::path::Path::new("/proc").join(pid.trim()).exists());
    assert!(matches!(
        clone
            .core
            .children
            .dispatch(side_effect(), options(Duration::from_secs(3), 4096), None),
        Err(Error::Closed)
    ));
    assert!(!fixture.path("ran").exists());
    let closer = std::thread::spawn(move || clone.close_ordinary());
    let repeated = server.close_ordinary();
    assert!(
        matches!(
            repeated
                .as_ref()
                .map_err(libtmux_core::driver::Error::operation_error),
            Err(Some(Error::CleanupPending(_)))
        ),
        "{repeated:?}"
    );
    assert!(matches!(
        closer
            .join()
            .unwrap()
            .as_ref()
            .map_err(libtmux_core::driver::Error::operation_error),
        Err(Some(Error::CleanupPending(_)))
    ));
    drop(release);
    server.close_ordinary().expect("real child is reaped");
    fixture.assert_reaped("pid");
    server.close_ordinary().expect("completion is repeatable");
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_close_retains_cleanup_failure_after_the_caller_returns() {
    let fixture = fixture::Fixture::new();
    let gate = Arc::new(CleanupGate {
        fail: true,
        ..CleanupGate::default()
    });
    let release = ReleaseCleanup(gate.clone());
    let children = Children {
        cleanup_gate: Some(gate.clone()),
        ..Children::with_limit(1)
    };
    let mut server = Server::at(fixture.path("socket")).unwrap();
    Arc::make_mut(&mut server.core).children = children.clone();
    let command = fixture.child(fixture::PARKED);
    let request = options(Duration::from_secs(5), 4096);
    let cancellation = request.cancellation.clone();
    let caller = std::thread::spawn(move || children.dispatch(command, request, None));
    fixture.wait_for("pid");
    cancellation.cancel();
    gate.wait_for_owner();
    assert!(matches!(
        caller.join().unwrap(),
        Err(Error::CleanupPending(_))
    ));
    assert!(matches!(
        server
            .close_ordinary()
            .as_ref()
            .map_err(libtmux_core::driver::Error::operation_error),
        Err(Some(Error::CleanupPending(_)))
    ));
    drop(release);
    for holder in [&server, &server.clone()] {
        let error = holder
            .close_ordinary()
            .expect_err("late cleanup failure survives its caller");
        let Some(Error::Shutdown(summary)) = error.operation_error() else {
            panic!("{error}")
        };
        assert!(
            summary.contains("injected cleanup signal failure"),
            "{summary}"
        );
        assert!(summary.len() <= 1024, "cleanup history is bounded");
    }
    fixture.assert_reaped("pid");
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_close_retains_ownership_and_failure_when_the_worker_panics() {
    let fixture = fixture::Fixture::new();
    let gate = Arc::new(CleanupGate {
        panic: true,
        ..CleanupGate::default()
    });
    let release = ReleaseCleanup(gate.clone());
    let children = Children {
        cleanup_gate: Some(gate.clone()),
        ..Children::with_limit(1)
    };
    let mut server = Server::at(fixture.path("socket")).unwrap();
    Arc::make_mut(&mut server.core).children = children.clone();
    let command = fixture.child(fixture::PARKED);
    let request = options(Duration::from_secs(5), 4096);
    let cancellation = request.cancellation.clone();
    let caller = std::thread::spawn(move || children.dispatch(command, request, None));
    fixture.wait_for("pid");
    cancellation.cancel();
    gate.wait_for_owner();
    assert!(matches!(
        caller.join().unwrap(),
        Err(Error::CleanupPending(_))
    ));
    assert!(matches!(
        server
            .close_ordinary()
            .as_ref()
            .map_err(libtmux_core::driver::Error::operation_error),
        Err(Some(Error::CleanupPending(_)))
    ));
    drop(release);
    for holder in [&server, &server.clone()] {
        let error = holder
            .close_ordinary()
            .expect_err("worker unwind is retained after reaping");
        assert!(
            matches!(
                error.operation_error(),
                Some(Error::Shutdown(cause)) if cause == "subprocess supervisor panicked"
            ),
            "{error}"
        );
    }
    fixture.assert_reaped("pid");
}

#[test]
fn ordinary_close_allows_an_admitted_request_to_finish() {
    let fixture = fixture::Fixture::new();
    let children = Children::with_limit(1);
    let worker = children.clone();
    let command = fixture.child(fixture::PARKED);
    let caller = std::thread::spawn(move || {
        worker.dispatch(command, options(Duration::from_secs(5), 4096), None)
    });
    fixture.wait_for("pid");
    let mut server = Server::at(fixture.path("socket")).unwrap();
    Arc::make_mut(&mut server.core).children = children.clone();
    let closer = server.clone();
    let close = std::thread::spawn(move || closer.close_ordinary());
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let refused = children.dispatch(
            fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()"),
            options(Duration::from_secs(3), 4096),
            None,
        );
        match refused {
            Err(Error::Closed) => break,
            Err(Error::Busy { limit: 1 }) => {
                assert!(Instant::now() < end, "close did not stop admission");
                std::thread::sleep(Duration::from_millis(2));
            }
            other => panic!("request was not refused: {other:?}"),
        }
    }
    assert!(!fixture.path("ran").exists());
    std::fs::write(fixture.path("release"), b"").unwrap();
    assert!(caller.join().unwrap().unwrap().0.status.success());
    close
        .join()
        .unwrap()
        .expect("admitted child finishes without cancellation");
    assert!(matches!(
        server.generation().unwrap_err().operation_error(),
        Some(Error::Closed)
    ));
    assert!(matches!(
        server
            .clone()
            .new_session(libtmux_core::NewSession::new("closed"))
            .unwrap_err()
            .operation_error(),
        Some(Error::Closed)
    ));
    server.close_ordinary().unwrap();
}

#[test]
fn ordinary_close_and_concurrent_admission_have_one_order_across_clones() {
    let fixture = fixture::Fixture::new();
    let mut server = Server::at(fixture.path("socket")).unwrap();
    Arc::make_mut(&mut server.core).children = Children::with_limit(8);
    let start = Arc::new(std::sync::Barrier::new(9));
    let workers: Vec<_> = (0..8)
        .map(|index| {
            let clone = server.clone();
            let start = start.clone();
            let command = fixture.child(&format!(
                "import pathlib, sys; pathlib.Path(sys.argv[1], 'ran-{index}').touch()"
            ));
            std::thread::spawn(move || {
                start.wait();
                clone
                    .core
                    .children
                    .dispatch(command, options(Duration::from_secs(3), 4096), None)
            })
        })
        .collect();
    start.wait();
    server
        .close_ordinary()
        .expect("all earlier admissions finish");
    for (index, worker) in workers.into_iter().enumerate() {
        match worker.join().unwrap() {
            Ok((output, false)) => {
                assert!(output.status.success());
                assert!(fixture.path(&format!("ran-{index}")).exists());
            }
            Err(Error::Closed) => assert!(!fixture.path(&format!("ran-{index}")).exists()),
            other => panic!("admission and close disagreed: {other:?}"),
        }
    }
    server.close_ordinary().unwrap();
}

#[test]
fn drains_both_streams_before_waiting_for_exit() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, threading\na=threading.Thread(target=lambda: os.write(1,b'a'*131072))\nb=threading.Thread(target=lambda: os.write(2,b'b'*131072))\na.start(); b.start(); a.join(); b.join()",
    );
    let (output, late) = Children::default()
        .dispatch(command, options(Duration::from_secs(3), 131_072), None)
        .expect("both writers finish");
    assert!(output.status.success());
    assert!(!late);
    assert_eq!(output.stdout, vec![b'a'; 131_072]);
    assert_eq!(output.stderr, vec![b'b'; 131_072]);
}

#[test]
fn version_probes_discard_stdout_before_spawning_the_client() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child("import os\nos.write(1,b'x'*131072)\nos.write(2,b'version')");
    let (output, late) = Children::default()
        .dispatch_probe(command, options(Duration::from_secs(3), 16))
        .expect("stdout cannot retain or overflow a version probe");
    assert!(output.status.success());
    assert!(!late);
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"version");
}

#[test]
fn rejects_a_request_before_spawning_after_its_deadline() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let result = Children::default().dispatch(command, options(Duration::ZERO, 16), None);
    assert!(matches!(result, Err(Error::BeforeSpawn)));
    assert!(!fixture.path("ran").exists());
}

#[test]
fn cancellation_before_spawn_cannot_run_the_request() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let request = options(Duration::from_secs(3), 16);
    request.cancellation.cancel();
    let error = Children::default()
        .dispatch(command, request, None)
        .expect_err("cancelled request is not started");
    assert!(matches!(error, Error::CancelledBeforeSpawn));
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(!fixture.path("ran").exists());
}

#[test]
fn a_missing_executable_has_no_submitted_effect() {
    let fixture = fixture::Fixture::new();
    let error = Children::default()
        .dispatch(
            Command::new(fixture.path("missing")),
            options(Duration::from_secs(3), 16),
            None,
        )
        .expect_err("executable is absent");
    assert_eq!(error.effect(), Effect::NotSubmitted);
    assert!(matches!(error, Error::Spawn(source) if source.kind() == std::io::ErrorKind::NotFound));
}

#[cfg(target_os = "linux")]
#[test]
fn each_stream_limit_reclaims_the_child() {
    for (fd, stream) in [(1, "stdout"), (2, "stderr")] {
        let fixture = fixture::Fixture::new();
        let mut command = fixture.child(
            "import os, sys, time\nfrom pathlib import Path\nPath(sys.argv[1], 'pid').write_text(str(os.getpid()))\nos.write(int(sys.argv[2]), b'x'*4097)\ntime.sleep(30)",
        );
        command.arg(fd.to_string());
        let result =
            Children::default().dispatch(command, options(Duration::from_secs(3), 4096), None);
        assert!(
            matches!(result, Err(Error::OutputLimit { stream: actual, limit: 4096 }) if actual == stream)
        );
        fixture.assert_reaped("pid");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn closed_pipes_do_not_hide_a_stalled_child() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, sys, time\nfrom pathlib import Path\nPath(sys.argv[1], 'pid').write_text(str(os.getpid()))\nos.close(1); os.close(2); time.sleep(30)",
    );
    let started = Instant::now();
    let result =
        Children::default().dispatch(command, options(Duration::from_millis(500), 4096), None);
    assert!(matches!(result, Err(Error::Deadline)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    fixture.assert_reaped("pid");
}

#[cfg(target_os = "linux")]
#[test]
fn a_child_that_leaves_its_group_is_still_killed_and_reaped() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, sys, time\nfrom pathlib import Path\nos.setpgid(0, os.getpgid(os.getppid()))\nPath(sys.argv[1], 'pid').write_text(str(os.getpid()))\ntime.sleep(30)",
    );
    let result =
        Children::default().dispatch(command, options(Duration::from_millis(500), 4096), None);
    assert!(matches!(result, Err(Error::Deadline)), "{result:?}");
    fixture.assert_reaped("pid");
}

#[cfg(target_os = "linux")]
#[test]
fn cancellation_reclaims_a_running_child_and_its_descendant() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, subprocess, sys, time\nfrom pathlib import Path\nroot=Path(sys.argv[1])\n(root/'pid').write_text(str(os.getpid()))\nchild=subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n(root/'descendant').write_text(str(child.pid))\ntime.sleep(30)",
    );
    let request = options(Duration::from_secs(10), 4096);
    let cancellation = request.cancellation.clone();
    let worker = std::thread::spawn(move || Children::default().dispatch(command, request, None));
    fixture.wait_for("descendant");
    cancellation.cancel();
    let result = worker.join().expect("caller joins");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    fixture.assert_reaped("pid");
    fixture.assert_stopped("descendant");
}

#[cfg(target_os = "linux")]
#[test]
fn a_dead_group_leader_does_not_hide_descendants_holding_its_pipes() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, subprocess, sys\nfrom pathlib import Path\nroot=Path(sys.argv[1])\n(root/'pid').write_text(str(os.getpid()))\nchild=subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n(root/'descendant').write_text(str(child.pid))",
    );
    let result =
        Children::default().dispatch(command, options(Duration::from_millis(500), 4096), None);
    assert!(matches!(result, Err(Error::Deadline)), "{result:?}");
    fixture.assert_reaped("pid");
    fixture.assert_stopped("descendant");
}

#[cfg(all(target_os = "linux", feature = "test-support"))]
#[test]
fn dropping_a_borrowed_server_reaps_clients_and_preserves_the_daemon()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::blocking::test::{TestServer, install_executable};
    use std::collections::BTreeSet;

    let owner = TestServer::new()?;
    let keeper = owner.session("keeper")?;
    let socket = owner.socket_path().to_owned();
    let directory = socket.parent().ok_or("missing socket directory")?;
    let entries = || {
        std::fs::read_dir(directory)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<BTreeSet<_>>>()
    };
    let baseline = entries()?;
    let recorder = fixture::Fixture::new();
    let executable = recorder.path("tmux");
    install_executable(
        &executable,
        r#"#!/bin/sh
set -eu
echo "$$" >> "$0.pids"
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#,
    )?;
    let borrowed = Server::builder()
        .socket_path(&socket)
        .tmux_executable(executable)
        .build()?;
    let clone = borrowed.clone();
    let session = borrowed
        .sessions()?
        .into_iter()
        .find(|session| session.key() == keeper.key())
        .ok_or("borrowed client missed the keeper")?;
    drop(borrowed);
    assert!(clone.session_by_key(keeper.key())?.is_some());
    drop(clone);
    assert_eq!(session.refreshed()?.key(), keeper.key());
    drop(session);

    let pids = std::fs::read_to_string(recorder.path("tmux.pids"))?;
    assert!(!pids.is_empty(), "the wrapper must observe a client");
    for pid in pids.lines() {
        fixture::assert_pid_reaped(pid.parse()?);
    }
    assert_eq!(entries()?, baseline);
    assert_eq!(keeper.refreshed()?.key(), keeper.key());
    assert!(socket.try_exists()?);
    owner.shutdown()?;
    assert!(!socket.try_exists()?);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn successful_completion_stops_descendants_before_reaping_the_leader() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os, subprocess, sys\nfrom pathlib import Path\nroot=Path(sys.argv[1])\n(root/'pid').write_text(str(os.getpid()))\nchild=subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n(root/'descendant').write_text(str(child.pid))",
    );
    let (output, _) = Children::default()
        .dispatch(command, options(Duration::from_secs(3), 4096), None)
        .expect("leader exits successfully");
    assert!(output.status.success());
    fixture.assert_reaped("pid");
    fixture.assert_stopped("descendant");
}

#[cfg(target_os = "linux")]
#[test]
fn pipe_setup_failure_after_spawn_reclaims_the_process() {
    let (spawned, receiver) = std::sync::mpsc::channel();
    let children = Children {
        reject_pipe_setup: Some(spawned),
        ..Children::default()
    };
    let mut command = Command::new("sleep");
    command.arg("30");
    let result = children.dispatch(command, options(Duration::from_secs(3), 4096), None);
    assert!(matches!(result, Err(Error::LostReply(_))), "{result:?}");
    let pid = receiver
        .try_recv()
        .expect("pipe setup received a spawned child");
    fixture::assert_pid_reaped(pid);
}

#[test]
fn clones_share_admission_and_release_a_completed_slot() {
    let fixture = fixture::Fixture::new();
    let children = Children::with_limit(1);
    let worker = children.clone();
    let parked = fixture.child(fixture::PARKED);
    let first = std::thread::spawn(move || {
        worker.dispatch(parked, options(Duration::from_secs(3), 4096), None)
    });
    fixture.wait_for("pid");
    let side_effect =
        || fixture.child("import pathlib, sys; pathlib.Path(sys.argv[1], 'ran').touch()");
    let extra = children.dispatch(side_effect(), options(Duration::from_secs(3), 4096), None);
    assert!(matches!(extra, Err(Error::Busy { limit: 1 })));
    assert!(!fixture.path("ran").exists());
    std::fs::write(fixture.path("release"), b"").expect("release first child");
    assert!(
        first
            .join()
            .expect("caller joins")
            .expect("first child finishes")
            .0
            .status
            .success()
    );
    assert!(
        children
            .dispatch(side_effect(), options(Duration::from_secs(3), 4096), None)
            .expect("slot reused")
            .0
            .status
            .success()
    );
    assert!(fixture.path("ran").exists());
}

#[test]
fn an_elapsed_budget_preserves_stdout_already_in_the_pipe() {
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    let fixture = fixture::Fixture::new();
    let child = fixture
        .child("import os,pathlib,time; os.write(1,b'already written'); pathlib.Path('wrote').write_text('1'); time.sleep(30)")
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("writer starts");
    let mut child = super::OwnedChild::new(child);
    fixture.wait_for("wrote");
    let mut stdout = Vec::new();
    let result = super::drain(
        &mut child,
        &options(Duration::ZERO, 4096),
        &mut stdout,
        &mut Vec::new(),
        super::StdioMode::Collect,
        None,
    );
    child.finish().expect("writer reaped");
    assert!(matches!(result, Err(Error::Deadline)));
    assert_eq!(stdout, b"already written");
}

#[test]
fn cancellation_keeps_a_complete_receipt_written_after_the_initial_read() {
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;

    const COMPLETE: &[u8] =
        b"libtmux-create:abababababababababababababababab 123 456 %7 $8 @9 :end\n";
    const MALFORMED: &[u8] =
        b"libtmux-create:abababababababababababababababab 123 456 %x $8 @9 :end\n";
    let fixture = fixture::Fixture::new();
    let receipt = super::CreationReceipt::Ordinary {
        socket: fixture.path("socket"),
        nonce: libtmux_core::CreationNonce::from_bytes([0xab; 16]),
        kind: libtmux_core::CreationKind::Window,
    };
    let mut overflow = COMPLETE.to_vec();
    overflow.extend_from_slice(b"trailing output\n");
    let cases: &[(&[u8], usize, bool)] = &[
        (COMPLETE, COMPLETE.len(), true),
        (&overflow, COMPLETE.len(), true),
        (&COMPLETE[..COMPLETE.len() - 1], COMPLETE.len(), false),
        (b"creation failed\n", COMPLETE.len(), false),
        (MALFORMED, MALFORMED.len(), false),
        (COMPLETE, COMPLETE.len() - 1, false),
    ];
    for &(written, limit, created) in cases {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let mut output = super::Pipe::new(reader, "stdout").unwrap();
        let options = options(Duration::from_secs(1), limit);
        let mut stdout = Vec::new();
        let cause = output
            .read_ready_before_stop(options.stream_budget("stdout"), &mut stdout, || {
                writer.write_all(written).unwrap();
                options.cancellation.cancel();
                assert!(options.is_cancelled());
                Some(Error::Cancelled)
            })
            .expect_err("collection is cancelled");
        assert_eq!(stdout.as_slice(), &written[..written.len().min(limit)]);
        if written.len() > limit {
            let Error::CollectionInterrupted { primary, read } = &cause else {
                panic!("expected cancellation and overflow: {cause:?}");
            };
            assert!(matches!(**primary, Error::Cancelled));
            assert!(matches!(
                **read,
                Error::OutputLimit { stream: "stdout", limit: found } if found == limit
            ));
        } else {
            assert!(matches!(cause, Error::Cancelled));
        }
        let error = super::interrupted(Some(&receipt), &stdout, cause);
        if created {
            let Error::CreationInterrupted { receipt, .. } = error else {
                panic!("{error}")
            };
            assert_eq!(receipt.window().to_string(), "@9");
            assert_eq!(receipt.pane().id().to_string(), "%7");
        } else {
            assert_eq!(error.effect(), Effect::Unknown);
        }
    }
}

#[test]
fn a_reported_stop_retains_its_cause_and_the_stdout_io_error() {
    let file = std::fs::File::options()
        .write(true)
        .open("/dev/null")
        .unwrap();
    let mut output = super::Pipe::new(file, "stdout").unwrap();
    let budget = options(Duration::from_secs(1), 4096).stream_budget("stdout");
    let mut stdout = Vec::new();
    assert!(matches!(
        output.read_ready_before_stop(budget, &mut stdout, || None),
        Err(Error::LostReply(_))
    ));
    let combined = output
        .read_ready_before_stop(budget, &mut stdout, || Some(Error::Deadline))
        .unwrap_err();
    let Error::CollectionInterrupted { primary, read } = &combined else {
        panic!("expected both failures: {combined:?}");
    };
    assert!(matches!(**primary, Error::Deadline));
    assert!(matches!(
        read.as_ref(),
        Error::LostReply(error) if error.raw_os_error() == Some(rustix::io::Errno::BADF.raw_os_error())
    ));
    let object_error = crate::blocking::Error::from(combined);
    assert_eq!(object_error.kind(), crate::blocking::ErrorKind::Timeout);
    assert_eq!(object_error.operation_effect(), Some(Effect::Unknown));
    assert!(stdout.is_empty());
}

fn wait_for_real_tmux_stdout(reader: &std::fs::File) {
    let mut ready = [rustix::event::PollFd::new(
        reader,
        rustix::event::PollFlags::empty(),
    )];
    let timeout = rustix::event::Timespec::try_from(Duration::from_secs(5)).unwrap();
    assert_eq!(rustix::event::poll(&mut ready, Some(&timeout)).unwrap(), 1);
    assert!(ready[0].revents().contains(rustix::event::PollFlags::HUP));
}

fn overflowing_creation_server(
    fixture: &crate::blocking::native_contracts::Fixture,
    before_read: fn(&ActiveRequest, &std::fs::File),
) -> Server {
    let trailer = "x".repeat(2048);
    fixture.checked([
        "set-hook",
        "-g",
        "after-new-session",
        &format!("display-message -p {trailer}"),
    ]);
    let mut server = Server::builder()
        .socket_path(fixture.server.socket_path())
        .tmux_executable(fixture.server.tmux_executable())
        .default_timeout(Duration::from_millis(750))
        .output_limits(crate::blocking::OutputLimits::default().max_stdout_bytes(1024))
        .build()
        .unwrap();
    Arc::get_mut(&mut server.core)
        .unwrap()
        .children
        .before_creation_stdout = Some(before_read);
    server
}

fn check_combined_creation_error(
    fixture: &crate::blocking::native_contracts::Fixture,
    error: &Error,
    cancelled: bool,
) {
    assert_eq!(error.effect(), Effect::Created);
    let Error::CreationInterrupted { receipt, source } = error else {
        panic!("expected a complete live creation receipt: {error:?}");
    };
    assert_eq!(
        fixture.server.observe_pane(receipt.pane().id()).unwrap(),
        *receipt.pane()
    );
    let Error::CollectionInterrupted { primary, read } = source.as_ref() else {
        panic!("expected a stop with the stdout error: {source:?}");
    };
    assert!(matches!(
        (cancelled, primary.as_ref()),
        (true, Error::Cancelled) | (false, Error::Deadline)
    ));
    assert!(matches!(
        read.as_ref(),
        Error::OutputLimit {
            stream: "stdout",
            limit: 1024
        }
    ));
    assert_eq!(
        std::error::Error::source(source.as_ref())
            .unwrap()
            .to_string(),
        primary.to_string()
    );
}

#[test]
fn combined_creation_failure_raw_cancellation() {
    let fixture = crate::blocking::native_contracts::Fixture::new();
    let server = overflowing_creation_server(&fixture, |options, reader| {
        wait_for_real_tmux_stdout(reader);
        options.cancellation.cancel();
    });
    let cancelled = CancellationToken::default();
    let options = crate::blocking::RequestOptions::default()
        .timeout(crate::blocking::RequestTimeout::After(Duration::from_secs(
            5,
        )))
        .max_stdout_bytes(1024)
        .max_stderr_bytes(1024)
        .cancellation(cancelled.clone());
    let request = libtmux_core::NewSession::new("raw-combined").command("exec sleep 30");
    let error = server.new_session_with(request, options).unwrap_err();
    assert!(cancelled.is_cancelled());
    check_combined_creation_error(&fixture, error.operation_error().unwrap(), true);
}

#[test]
fn combined_creation_failure_object_deadline() {
    let fixture = crate::blocking::native_contracts::Fixture::new();
    let server = overflowing_creation_server(&fixture, |options, reader| {
        wait_for_real_tmux_stdout(reader);
        assert!(options.deadline().is_some());
        while !options.is_late() {
            std::thread::park_timeout(options.remaining(Duration::from_secs(1)));
        }
    });
    let request = libtmux_core::NewSession::new("object-combined").command("exec sleep 30");
    let error = server.new_session(request).unwrap_err();
    assert_eq!(error.kind(), crate::blocking::ErrorKind::PartialEffect);
    assert_eq!(error.operation_effect(), Some(Effect::Created));
    assert!(error.creation_receipt().is_some());
    check_combined_creation_error(&fixture, error.operation_error().unwrap(), false);
}

#[test]
fn interrupted_creation_retains_only_a_complete_typed_receipt() {
    let fixture = fixture::Fixture::new();
    let socket = fixture.path("socket");
    for (bytes, created) in [
        ("%begin 1 2 0\\n123 456 %7 $8 @9\\n%end 1 2 0\\n", true),
        ("%begin 1 2 0\\n123 456 %7 $8 @9\\n%end 1 ", false),
    ] {
        let command = fixture.child(&format!(
            "import os,time\nos.write(1,b'{bytes}')\ntime.sleep(30)"
        ));
        let error = Children::default()
            .dispatch(
                command,
                options(Duration::from_millis(500), 4096),
                Some(socket.clone()),
            )
            .expect_err("reply stops before terminal exit");
        if created {
            let Error::CreationInterrupted { receipt, source } = error else {
                panic!("{error}")
            };
            assert_eq!(receipt.session().to_string(), "$8");
            assert_eq!(receipt.window().to_string(), "@9");
            assert_eq!(receipt.pane().id().to_string(), "%7");
            assert!(matches!(*source, Error::Deadline));
        } else {
            assert!(matches!(error, Error::Deadline));
            assert_eq!(error.effect(), Effect::Unknown);
        }
    }
}

#[test]
fn stdout_limit_keeps_a_receipt_already_inside_the_byte_budget() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child(
        "import os,time\nos.write(1,b'%begin 1 2 0\\n123 456 %7 $8 @9\\n%end 1 2 0\\n'+b'x'*8192)\ntime.sleep(30)",
    );
    let error = Children::default()
        .dispatch(
            command,
            options(Duration::from_secs(3), 4096),
            Some(fixture.path("socket")),
        )
        .expect_err("stdout exceeds its budget after creation");
    let Error::CreationInterrupted { receipt, source } = error else {
        panic!("{error}")
    };
    assert_eq!(receipt.session().to_string(), "$8");
    assert!(matches!(
        *source,
        Error::OutputLimit {
            stream: "stdout",
            limit: 4096
        }
    ));
}

#[test]
fn receipt_shaped_capture_bytes_remain_an_observation_failure() {
    let fixture = fixture::Fixture::new();
    let command = fixture.child("import os,time\nos.write(1,b'%begin 1 2 0\\n123 456 %7 $8 @9\\n%end 1 2 0\\n')\ntime.sleep(30)");
    let error = Children::default()
        .dispatch(command, options(Duration::from_millis(500), 4096), None)
        .expect_err("capture reply has no terminal exit")
        .during_read(libtmux_core::CommandKind::CapturePane);
    assert_eq!(error.effect(), Effect::Observation);
    assert!(matches!(error, Error::ObservationFailed { .. }));
}

#[test]
fn raw_requests_report_the_command_and_whether_it_was_submitted() {
    let fixture = fixture::Fixture::new();
    let server = Server::builder()
        .socket_path(fixture.path("socket"))
        .dispatch_limits(
            crate::blocking::DispatchLimits::default()
                .max_in_flight(1)
                .acquire_timeout(Some(Duration::from_millis(10))),
        )
        .build()
        .unwrap();
    let permit = server
        .core
        .children
        .reserve_ordinary(&options(Duration::from_secs(2), 1024))
        .unwrap();
    let error = server
        .cmd(crate::blocking::Command::new("list-sessions"))
        .unwrap_err();
    assert!(
        matches!(
            error,
            crate::blocking::Error::Overloaded { in_flight: 1, .. }
        ),
        "{error:?}"
    );
    drop(permit);
    server.shutdown().unwrap();
    let error = server
        .cmd(crate::blocking::Command::new("list-sessions"))
        .unwrap_err();
    assert!(
        matches!(error, crate::blocking::Error::ExecutorShutdown { .. }),
        "{error:?}"
    );

    // Reusing a writable inode would make the native command fail to start.
    #[cfg(target_os = "linux")]
    let _writable_executable = std::fs::File::create(fixture.path("tmux-stalled")).unwrap();
    let mut server = stalled_native_server(&fixture, Duration::from_millis(90));
    let gate = Arc::new(CleanupGate::default());
    let release = ReleaseCleanup(gate.clone());
    for (name, expected_before_dispatch, hold_cleanup) in [
        ("list-sessions", true, false),
        ("-V", false, false),
        ("-V", false, true),
    ] {
        if hold_cleanup {
            Arc::make_mut(&mut server.core).children.cleanup_gate = Some(gate.clone());
        }
        let request = crate::blocking::Command::new(name);
        let expected = request.summary();
        let error = server.cmd(request).unwrap_err();
        if hold_cleanup {
            gate.wait_for_owner();
        }
        let primary = match &error {
            crate::blocking::Error::OperationCleanupPending { source } => source.as_ref(),
            error if !hold_cleanup => error,
            _ => panic!("cleanup is held: {error:?}"),
        };
        let crate::blocking::Error::Timeout {
            command,
            before_dispatch,
            ..
        } = primary
        else {
            panic!("{error:?}");
        };
        assert_eq!(command, &expected);
        assert_eq!(*before_dispatch, expected_before_dispatch);
    }
    drop(release);
    server.shutdown().unwrap();
}
