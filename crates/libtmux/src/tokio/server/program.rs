use std::ffi::OsStr;

use libtmux_core::supervision::{ProgramHold, ProgramPane, ProgramSight};
use libtmux_core::{CreatedWindow, OrdinaryPaneObservation};

use super::Server;
use crate::tokio::internal::time::Instant;
use crate::tokio::internal::{listing, operation};
use crate::tokio::{Error, ObjectKind, PaneId};

/// How many times tmux is asked what a pane holds before the read fails.
///
/// tmux 3.7 and newer give up on a format 100 ms after they began it, which a
/// loaded machine can cause, and send the part they have.
const LOOKS: u8 = 3;

/// How many times tmux is asked to remove a pane that still holds its program.
const REMOVALS: u8 = 3;

impl Server {
    /// Look at an owned program's pane, and refuse one that is not known to hold it.
    pub(in crate::tokio) async fn observe_program(
        &self,
        pane: &PaneId,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        self.observe_program_until(pane, self.core.operation_deadline())
            .await
    }

    pub(in crate::tokio) async fn observe_program_until(
        &self,
        pane: &PaneId,
        deadline: Option<Instant>,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        match self.look_at_program(pane, deadline).await? {
            (observed, ProgramHold::Program(program)) => Ok((observed, program)),
            _ => Err(Error::from_object_gone(
                ObjectKind::Program,
                pane.to_string(),
            )),
        }
    }

    /// Ask tmux what an owned program's pane holds.
    pub(in crate::tokio) async fn program_hold(&self, pane: &PaneId) -> Result<ProgramHold, Error> {
        let deadline = self.core.operation_deadline();
        let (_, hold) = self.look_at_program(pane, deadline).await?;
        Ok(hold)
    }

    async fn look_at_program(
        &self,
        pane: &PaneId,
        deadline: Option<Instant>,
    ) -> Result<(OrdinaryPaneObservation, ProgramHold), Error> {
        let mut looks = LOOKS;
        loop {
            let nonce = operation::nonce()?;
            let probe = ProgramPane::new(pane).probe(nonce);
            looks -= 1;
            return match self.probe_pane_until(probe, deadline).await {
                Err(Error::CoreOperation { source })
                    if looks > 0 && matches!(*source, libtmux_core::Error::InvalidKey) =>
                {
                    continue;
                }
                Err(error @ Error::CoreOperation { .. }) if error.is_object_gone() => {
                    Err(Error::from_object_gone(ObjectKind::Pane, pane.to_string()))
                }
                Err(error) => Err(error),
                Ok(observed) => match ProgramHold::of(&observed) {
                    Some(hold) => Ok((observed, hold)),
                    None => Err(libtmux_core::Error::InvalidKey.into()),
                },
            };
        }
    }

    /// Have the pane's output read and discarded, unless a pipe takes it already.
    pub(in crate::tokio) async fn drain_program(&self, pane: &PaneId) -> Result<(), Error> {
        listing::mutate(&self.core, "pipe-pane", ProgramPane::new(pane).drain()).await
    }

    /// Whether the mark the placeholder left is still the oldest row of the pane.
    pub(in crate::tokio) async fn program_is_marked(&self, pane: &PaneId) -> Result<bool, Error> {
        let oldest = ProgramPane::new(pane).oldest_row();
        let result = self.core.execute_guarded(oldest).await?;
        Ok(ProgramPane::is_marked(result.stdout()))
    }

    /// Remove a program's pane, and leave one that holds something else.
    ///
    /// A pane that may still hold the program is an error when it stays.
    ///
    /// tmux finds the pane by its ID, wherever it was moved, and removes the
    /// window and the session with it when nothing else is left in them.
    pub(in crate::tokio) async fn remove_program(
        &self,
        window: &CreatedWindow,
    ) -> Result<(), Error> {
        let pane = window.pane().id();
        let server = self.bound_to(window.generation())?;
        let mut attempts = REMOVALS;
        loop {
            let remove = ProgramPane::new(&pane).remove();
            let result = match server.core.execute_guarded(remove).await {
                // Another daemon answers, so the pane ended with the one that had it.
                Err(error) if error.is_object_gone() => return Ok(()),
                result => result?,
            };
            if result.success() {
                return Ok(());
            }
            // The refusal does not say why, and only a pane without the program may stay.
            match server.program_hold(&pane).await {
                Err(error) if error.is_object_gone() => return Ok(()),
                Err(error) => return Err(error),
                Ok(ProgramHold::Other) => return Ok(()),
                Ok(ProgramHold::Program(_)) if attempts > 1 => attempts -= 1,
                Ok(_) => {
                    let pane = Some(OsStr::new(pane.as_ref()));
                    return Err(Error::from_refused_result("kill-pane", &result, pane));
                }
            }
        }
    }
}
