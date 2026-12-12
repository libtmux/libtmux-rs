use std::path::{Path, PathBuf};

use super::*;
use crate::tokio::internal::core::{BuildContext, Core, CoreConfiguration, SocketSelection};
use crate::tokio::test::TestServer;
use crate::tokio::{CaptureOptions, Pane};

struct PollingFixture {
    guard: TestServer,
    _directory: tempfile::TempDir,
    client: Server,
    pane: Pane,
    executor: Arc<SubprocessExecutor>,
    armed: PathBuf,
    pid: PathBuf,
}

impl PollingFixture {
    async fn start(release: Option<Arc<Notify>>) -> Self {
        let guard = TestServer::new().await.unwrap();
        let session = guard.session("confirmation-cleanup").await.unwrap();
        let original = session.panes().await.unwrap().remove(0);
        let directory = crate::fixture::directory().unwrap();
        let executable = directory.path().join("filtered-native");
        let armed = directory.path().join("armed");
        let pid = directory.path().join("confirmation.pid");
        let native = guard.server().resolved_tmux_executable().unwrap();
        let quote = |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"));
        crate::tokio::test::install_executable(&executable, &format!(
            "#!/bin/sh\nfor argument; do\n case \"$argument\" in libtmux-pane:*|*libtmux-pane:exit:*) if [ -f {} ]; then printf '%s\\n' \"$$\" > {}; exec sleep 60; fi ;; esac\ndone\ncase \" $* \" in\n *' -N -C if-shell '*) {} \"$@\" | sed '$d' ;;\n *) exec {} \"$@\" ;;\nesac\n",
            quote(&armed), quote(&pid), quote(&native), quote(&native),
        )).unwrap();
        let budget = Duration::from_secs(5);
        let configuration = CoreConfiguration::resolve(
            &SocketSelection::Path(guard.server().socket_path().to_owned()),
            None,
            None,
            executable.as_os_str().to_owned(),
            budget,
            BuildContext::capture(),
        )
        .unwrap();
        let executor = Arc::new(
            SubprocessExecutor::new(executable.as_os_str(), budget).with_test_hooks(TestHooks {
                reported_group_signal_failure: Some(io::ErrorKind::PermissionDenied),
                cleanup_release: release,
                ..TestHooks::default()
            }),
        );
        let client = Server::from_core(Arc::new(Core::with_configured_test_executor(
            configuration,
            executor.clone(),
        )));
        let pane = client.pane_by_id(original.id()).await.unwrap().unwrap();
        assert_capture_error(
            &pane
                .capture_with(CaptureOptions::history().join_wrapped())
                .await
                .unwrap_err(),
        );
        std::fs::write(&armed, b"").unwrap();
        Self {
            guard,
            _directory: directory,
            client,
            pane,
            executor,
            armed,
            pid,
        }
    }

    async fn wait(&self) -> Error {
        self.pane
            .wait_for_text("never-printed", Duration::from_millis(400))
            .await
            .unwrap_err()
    }

    fn child_pid(&self) -> u32 {
        assert!(self.armed.is_file());
        std::fs::read_to_string(&self.pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
}

fn assert_capture_error(error: &Error) {
    assert!(
        matches!(error, Error::CoreOperation { source }
        if matches!(source.as_ref(), libtmux_core::Error::FramedRead)),
        "{error:?}"
    );
}

#[tokio::test]
async fn pane_exit_keeps_cleanup_errors_when_a_read_times_out() {
    for held in [false, true] {
        let release = held.then(|| Release(Arc::new(Notify::new())));
        let fixture = PollingFixture::start(release.as_ref().map(|r| r.0.clone())).await;
        let error = fixture.pane.wait_for_exit(BUDGET).await.unwrap_err();
        match error {
            Error::OperationAndCleanup { primary, cleanup } if !held => {
                assert_eq!(
                    primary.kind(),
                    crate::tokio::ErrorKind::Timeout,
                    "{primary:?}"
                );
                assert_cleanup_failure(&cleanup);
            }
            Error::OperationCleanupPending { source } if held => {
                assert_eq!(
                    source.kind(),
                    crate::tokio::ErrorKind::Timeout,
                    "{source:?}"
                );
            }
            other => panic!("the wait lost its cleanup evidence: {other:?}"),
        }
        drop(release);
        assert_cleanup_failure(&fixture.client.shutdown().await.unwrap_err());
        assert_reaped(fixture.child_pid());
        fixture.guard.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn awaited_poll_confirmation_keeps_cleanup_failure() {
    let fixture = PollingFixture::start(None).await;
    let error = fixture.wait().await;
    let pid = fixture.child_pid();
    assert_eq!(fixture.executor.active_request_count(), 0);
    assert_reaped(pid);
    let Error::OperationAndCleanup { primary, cleanup } = error else {
        panic!("wait lost its confirmation cleanup failure: {error:?}");
    };
    assert_capture_error(&primary);
    assert_cleanup_failure(&cleanup);
    let Error::WaitChild { request_id, .. } = cleanup.as_ref() else {
        unreachable!()
    };
    for client in [&fixture.client, &fixture.client.clone()] {
        let retained = client.shutdown().await.unwrap_err();
        assert_cleanup_failure(&retained);
        assert!(matches!(retained, Error::WaitChild { request_id: id, .. } if id == *request_id));
    }
    assert!(fixture.guard.server().check_alive().await.is_ok());
    fixture.guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn awaited_poll_confirmation_keeps_cleanup_pending() {
    let release = Release(Arc::new(Notify::new()));
    let fixture = PollingFixture::start(Some(release.0.clone())).await;
    let error = fixture.wait().await;
    let pid = fixture.child_pid();
    assert_eq!(fixture.executor.active_request_count(), 1);
    let native_pid = Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
    assert!(matches!(
        waitpid(Some(native_pid), WaitOptions::NOHANG),
        Ok(None)
    ));
    assert!(matches!(
        fixture.client.shutdown().await,
        Err(Error::ShutdownPending)
    ));
    assert!(matches!(
        fixture.client.cmd(Command::new("-V")).await,
        Err(Error::ExecutorShutdown { .. })
    ));
    drop(release);
    let mut retained_id = None;
    for client in [&fixture.client, &fixture.client.clone()] {
        let retained = client.shutdown().await.unwrap_err();
        assert_cleanup_failure(&retained);
        let Error::WaitChild { request_id, .. } = retained else {
            unreachable!()
        };
        if let Some(previous) = retained_id.replace(request_id) {
            assert_eq!(previous, request_id);
        }
    }
    assert_eq!(fixture.executor.active_request_count(), 0);
    assert_reaped(pid);
    assert!(fixture.guard.server().check_alive().await.is_ok());
    fixture.guard.shutdown().await.unwrap();
    let Error::OperationCleanupPending { source } = error else {
        panic!("wait lost its confirmation cleanup ownership: {error:?}");
    };
    assert_capture_error(&source);
}
