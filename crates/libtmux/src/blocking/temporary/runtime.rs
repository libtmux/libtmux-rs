use std::time::Duration;

use super::{Lifecycle, Server, TemporaryServerError};

impl Drop for super::TemporaryServer {
    fn drop(&mut self) {
        if self.lifecycle.is_some() {
            drop(self.server.shutdown());
        }
    }
}

pub(super) fn launch(
    job: impl FnOnce() -> Result<(Server, Lifecycle), TemporaryServerError>,
) -> Result<(Server, Lifecycle), TemporaryServerError> {
    job()
}

pub(super) fn generation(
    server: &Server,
    timeout: Duration,
) -> Result<crate::ServerGeneration, crate::TemporaryServerErrorKind> {
    server
        .generation_with(
            crate::blocking::RequestOptions::default()
                .timeout(crate::blocking::RequestTimeout::After(timeout)),
        )
        .map_err(|_| crate::TemporaryServerErrorKind::ReadinessProbeFailed)
}

pub(super) fn finish(lifecycle: Lifecycle, timeout: Duration) -> Result<(), TemporaryServerError> {
    lifecycle.finish(timeout)
}

pub(super) fn yield_now() {
    std::thread::yield_now();
}

pub(super) fn readiness_with_timeout(
    server: &Server,
    timeout: Duration,
) -> Result<Result<Option<u32>, ()>, ()> {
    let request = server
        .request_options(
            crate::blocking::RequestOptions::default()
                .timeout(crate::blocking::RequestTimeout::After(timeout)),
        )
        .map_err(|_| ())?;
    let (output, late) = server
        .core
        .output(["-N", "display-message", "-p", "#{pid}"], request, None)
        .map_err(|_| ())?;
    if late {
        return Err(());
    }
    if !output.status.success() {
        return Ok(Ok(None));
    }
    let value = std::str::from_utf8(&output.stdout).map_err(|_| ());
    Ok(value.and_then(|value| value.trim().parse::<u32>().map(Some).map_err(|_| ())))
}
