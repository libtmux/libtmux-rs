use std::time::Duration;

use super::TemporaryServerErrorKind;
use super::{Lifecycle, Server, TemporaryServerError};

impl Drop for super::TemporaryServer {
    fn drop(&mut self) {
        if self.lifecycle.is_some() {
            self.server.close_admission();
        }
    }
}

// A dropped join handle normally leaves queued work free to start later.
struct CancelLaunch(tokio::task::AbortHandle);

impl Drop for CancelLaunch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn launch(
    job: impl FnOnce() -> Result<(Server, Lifecycle), TemporaryServerError> + Send + 'static,
) -> Result<(Server, Lifecycle), TemporaryServerError> {
    let task = tokio::task::spawn_blocking(job);
    let _cancel = CancelLaunch(task.abort_handle());
    task.await.map_err(|_| {
        TemporaryServerError::at(TemporaryServerErrorKind::DaemonSpawnFailed, "startup task")
    })?
}

pub(super) async fn generation(
    server: &Server,
    timeout: Duration,
) -> Result<crate::ServerGeneration, TemporaryServerErrorKind> {
    tokio::time::timeout(timeout, server.generation())
        .await
        .map_err(|_| TemporaryServerErrorKind::StartupTimedOut)?
        .map_err(|_| TemporaryServerErrorKind::ReadinessProbeFailed)
}

// Awaited teardown (`shutdown` / `with_temporary`) runs blocking reap and
// directory cleanup on `spawn_blocking` so runtime worker threads stay free.
pub(super) async fn finish(
    lifecycle: Lifecycle,
    timeout: Duration,
) -> Result<(), TemporaryServerError> {
    tokio::task::spawn_blocking(move || lifecycle.finish(timeout))
        .await
        .map_err(|_| {
            TemporaryServerError::at(TemporaryServerErrorKind::ShutdownFailed, "cleanup task")
        })?
}

pub(super) async fn yield_now() {
    tokio::task::yield_now().await;
}

async fn readiness_probe(server: &Server) -> Result<Option<u32>, ()> {
    let output = server.daemon_pid().await.map_err(|_| ())?;
    if !output.success() {
        return Ok(None);
    }
    let value = output.stdout_utf8().map_err(|_| ())?.trim();
    value.parse::<u32>().map(Some).map_err(|_| ())
}

pub(super) async fn readiness_with_timeout(
    server: &Server,
    timeout: Duration,
) -> Result<Result<Option<u32>, ()>, ()> {
    if timeout == Duration::MAX {
        Ok(readiness_probe(server).await)
    } else {
        tokio::time::timeout(timeout, readiness_probe(server))
            .await
            .map_err(|_| ())
    }
}
