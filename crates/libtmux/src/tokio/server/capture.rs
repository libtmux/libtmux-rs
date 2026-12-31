use std::ffi::{OsStr, OsString};

use super::Server;
use crate::tokio::{Command, Error};

impl Server {
    pub(in crate::tokio) async fn capture_grid(
        &self,
        key: &libtmux_core::PaneKey,
        escapes: bool,
    ) -> Result<Vec<u8>, Error> {
        self.capture_grid_until(key, escapes, self.core.operation_deadline())
            .await
    }

    pub(in crate::tokio) async fn capture_grid_until(
        &self,
        key: &libtmux_core::PaneKey,
        escapes: bool,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<Vec<u8>, Error> {
        let mut command = Command::new("capture-pane")
            .arg("-p")
            .arg("-t")
            .arg(key.id().to_string());
        if escapes {
            command = command.arg("-e");
        }
        self.capture_ordinary_until(key, &command, (None, None), false, deadline)
            .await
    }

    pub(in crate::tokio) async fn capture_ordinary_until(
        &self,
        key: &libtmux_core::PaneKey,
        command: &Command,
        range: (Option<&str>, Option<&str>),
        pending: bool,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<Vec<u8>, Error> {
        if key.server_identity() != self.identity() {
            return Err(libtmux_core::Error::WrongEndpoint.into());
        }
        let observed = self.observe_pane_until(key.id(), deadline).await?;
        self.capture_observed_until(&observed, key, command, range, pending, deadline)
            .await
    }

    /// Capture only while the pane is still as `observed` found it.
    pub(in crate::tokio) async fn capture_observed_until(
        &self,
        observed: &libtmux_core::OrdinaryPaneObservation,
        key: &libtmux_core::PaneKey,
        command: &Command,
        range: (Option<&str>, Option<&str>),
        pending: bool,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<Vec<u8>, Error> {
        let ranged = !pending && (range.0.is_some() || range.1.is_some());
        let mut arguments = if ranged {
            observed.capture_range_arguments(self.socket_path(), key)?
        } else {
            observed.capture_arguments(self.socket_path(), key)?
        };
        arguments.extend(command.logical_words().skip(4).map(OsStr::to_os_string));
        if pending {
            arguments.push(OsString::from("-C"));
        }
        let (result, late) = self
            .execute_pane_read(arguments, "capture-pane", Some(key.generation()), deadline)
            .await?;
        if let Some(error) = libtmux_core::Error::absent_socket(
            self.socket_path(),
            result.exit_code(),
            result.stdout(),
            result.stderr(),
            late,
        ) {
            return Err(error.into());
        }
        let status = result.exit_code();
        let (stdout, stderr) = result.into_streams();
        if pending {
            observed.decode_pending_capture(status, stdout, &stderr, late)
        } else if ranged {
            observed.decode_capture_range(status, stdout, &stderr, late, range)
        } else {
            observed.decode_capture(status, stdout, &stderr, late)
        }
        .map_err(Into::into)
    }

    #[cfg(feature = "plan")]
    pub(in crate::tokio) async fn capture_bound_grid(
        &self,
        pane: crate::tokio::PaneId,
        escapes: bool,
    ) -> Result<Vec<u8>, Error> {
        self.capture_grid(&self.core.observed_key(pane)?, escapes)
            .await
    }

    pub(in crate::tokio) async fn observe_pane_until(
        &self,
        pane: crate::tokio::PaneId,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<libtmux_core::OrdinaryPaneObservation, Error> {
        let probe =
            libtmux_core::OrdinaryPaneProbe::new(pane, crate::tokio::internal::operation::nonce()?);
        self.probe_pane_until(probe, deadline).await
    }

    pub(in crate::tokio) async fn probe_pane_until(
        &self,
        probe: libtmux_core::OrdinaryPaneProbe,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<libtmux_core::OrdinaryPaneObservation, Error> {
        let (result, late) = self
            .execute_pane_read(
                probe.arguments(),
                "run-shell",
                self.core.expected_generation(),
                deadline,
            )
            .await?;
        probe
            .decode_result(self.socket_path(), &result, late)
            .map_err(Into::into)
    }

    pub(in crate::tokio) async fn execute_pane_read(
        &self,
        arguments: Vec<OsString>,
        command: &'static str,
        expected: Option<crate::tokio::ServerGeneration>,
        deadline: Option<crate::tokio::internal::time::Instant>,
    ) -> Result<(crate::tokio::CommandResult, bool), Error> {
        let guard = expected
            .map(|generation| {
                crate::tokio::internal::operation::nonce().map(|nonce| {
                    (
                        generation,
                        libtmux_core::OrdinaryGenerationProbe::new(nonce),
                    )
                })
            })
            .transpose()?;
        let arguments = match &guard {
            Some((generation, probe)) => probe.guard_read(*generation, &arguments)?,
            None => arguments,
        };
        let (result, late) = self
            .core
            .execute_guarded_observation(
                arguments,
                Command::new(command).summary(),
                crate::tokio::internal::operation::OperationContext::observation(deadline),
            )
            .await?;
        if let Some((expected, probe)) = guard {
            probe.check_read(expected, &result, late)?;
        }
        Ok((result, late))
    }
}
